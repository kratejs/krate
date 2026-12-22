import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, beforeEach, expect, test, vi } from 'vitest';
import { runOnce } from '../src/run-once.js';

let root = '';

beforeEach(() => {
  root = mkdtempSync(join(tmpdir(), 'krate-once-'));
});

afterEach(() => {
  rmSync(root, { recursive: true, force: true });
});

test('runs the work for the first caller and lets the others wait for it', async () => {
  let finished = false;
  const work = vi.fn(async () => {
    await new Promise((resolve) => setTimeout(resolve, 50));
    finished = true;
  });
  const dir = join(root, 'a', 'run');
  await Promise.all([1, 2, 3].map(() => runOnce(dir, work).then(() => expect(finished).toBe(true))));
  await runOnce(dir, work);
  expect(work).toHaveBeenCalledTimes(1);
});

test('gives every caller the error', async () => {
  const work = vi.fn(async () => {
    throw new Error('build failed');
  });
  const dir = join(root, 'run');
  await expect(runOnce(dir, work)).rejects.toThrow('build failed');
  await expect(runOnce(dir, work)).rejects.toThrow('build failed');
  expect(work).toHaveBeenCalledTimes(1);
});
