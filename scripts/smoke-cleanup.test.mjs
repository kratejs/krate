import assert from 'node:assert/strict';
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { removeDir } from './smoke-cleanup.mjs';

const busy = () => {
  throw Object.assign(new Error('busy'), { code: 'EBUSY' });
};

test('a directory goes with what is in it', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'krate-cleanup-'));
  mkdirSync(join(dir, 'a'));
  writeFileSync(join(dir, 'a/b'), 'x');
  await removeDir(dir);
  assert.equal(existsSync(dir), false);
});

test('a directory in use is tried again until it is free', async () => {
  let tries = 0;
  await removeDir('x', { remove: () => ++tries < 3 && busy() });
  assert.equal(tries, 3);
});

test('one that stays in use is an error that names the processes', async () => {
  await assert.rejects(removeDir('x', { within: 0, remove: busy, processes: () => 'left.exe' }), /still in use[^]*left\.exe/);
});

test('any other error ends it at once', async () => {
  let tries = 0;
  const remove = () => {
    tries++;
    throw Object.assign(new Error('no'), { code: 'EINVAL' });
  };
  await assert.rejects(removeDir('x', { remove }), /no/);
  assert.equal(tries, 1);
});
