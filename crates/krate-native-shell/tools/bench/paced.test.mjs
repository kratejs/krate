import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';

const script = readFileSync(new URL('./page.js', import.meta.url), 'utf8');

test('a 50 ms stall skips three deadlines and keeps the original clock', async () => {
  let now = 0;
  const positions = [];
  const sandbox = {
    performance: { now: () => now, timeOrigin: 123 },
    scrollTo({ top }) {
      positions.push(top);
    },
    setTimeout(step, delay) {
      now += delay + (positions.length === 1 ? 50 : 0);
      step();
    },
  };
  runInNewContext(script, sandbox);
  const { start_epoch_ms: start, updates } = await sandbox.krateBench.pacedScroll(60, 7, 4000);
  assert.equal(start, 123);
  assert.deepEqual(Array.from(updates, ([slot, time]) => [slot, time]), [[0, 0], [4, 67], [5, 84], [6, 100]]);
  assert.deepEqual(positions, [67, 333, 400, 467]);
});
