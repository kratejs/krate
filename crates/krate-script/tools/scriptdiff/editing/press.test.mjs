import assert from 'node:assert/strict';
import test from 'node:test';
import { press } from './press.mjs';

test('a slow first target does not join a click to the next double click', async (t) => {
  let now = 0;
  t.mock.method(performance, 'now', () => now);
  t.mock.method(globalThis, 'setTimeout', (resume, delay) => {
    now += delay;
    resume();
  });
  // As in BaseDocument::count_press, successive presses at the same point
  // form a single gesture until 500 ms has passed.
  const counts = [];
  let last = -Infinity;
  const e = {
    async mouse(kind) {
      if (kind !== 'down') return;
      counts.push(now - last < 500 ? counts.at(-1) + 1 : 1);
      last = now;
    },
  };
  const at = {};
  const target = () => [107, 32];
  // Reduced from "select events of a field". Clicks 2 and 3 both select.
  await press(e, at, () => {
    now += 500;
    return target();
  }, 1);
  await press(e, at, target, 2);
  assert.deepEqual(counts, [1, 1, 2]);
});
