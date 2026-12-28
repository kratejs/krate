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

test('inputAndPaint waits for requestAnimationFrame and a post-render MessageChannel task', async () => {
  let now = 10;
  let clicks = 0;
  const counted = { textContent: '0' };
  const seen = { textContent: '0' };
  const button = {
    click() {
      clicks++;
      counted.textContent = String(clicks);
      seen.textContent = String(clicks * 2);
    },
  };
  const elements = { count: button, counted, seen };
  const events = [];
  class FakeMessageChannel {
    constructor() {
      this.port1 = { onmessage: null, close() { events.push('close1'); } };
      this.port2 = {
        close() { events.push('close2'); },
        postMessage: () => {
          events.push('post');
          now += 4;
          this.port1.onmessage();
        },
      };
    }
  }
  const sandbox = {
    performance: { now: () => now, timeOrigin: 500 },
    document: { getElementById: (id) => elements[id] },
    MessageChannel: FakeMessageChannel,
    requestAnimationFrame(cb) {
      events.push('raf');
      now += 12;
      cb(now);
    },
  };
  runInNewContext(script, sandbox);
  const result = await sandbox.krateBench.inputAndPaint('click');
  assert.equal(result.ok, true);
  assert.equal(result.start, 510);
  assert.equal(result.end, 526);
  assert.deepEqual(events, ['raf', 'post', 'close1', 'close2']);
});

test('pacedScroll with recordFrames captures monotonically increasing post-render paint timestamps', async () => {
  let now = 0;
  const rafQueue = [];
  class FakeMessageChannel {
    constructor() {
      this.port1 = { onmessage: null, close() {} };
      this.port2 = {
        close() {},
        postMessage: () => {
          now += 1;
          this.port1.onmessage();
        },
      };
    }
  }
  const sandbox = {
    performance: { now: () => now, timeOrigin: 1000 },
    MessageChannel: FakeMessageChannel,
    scrollTo() {},
    requestAnimationFrame(cb) {
      rafQueue.push(cb);
      return rafQueue.length;
    },
    cancelAnimationFrame() {
      rafQueue.length = 0;
    },
    setTimeout(step, delay) {
      now += delay;
      const pending = rafQueue.splice(0);
      for (const cb of pending) cb(now);
      step();
    },
  };
  runInNewContext(script, sandbox);
  const promise = sandbox.krateBench.pacedScroll(60, 4, 4000, true);
  while (rafQueue.length) {
    now += 16;
    const pending = rafQueue.splice(0);
    for (const cb of pending) cb(now);
  }
  const { start_epoch_ms: start, updates, paint_epoch_ms: paints } = await promise;
  assert.equal(start, 1000);
  assert.equal(updates.length, 4);
  assert.ok(paints.length >= 2);
  for (let i = 1; i < paints.length; i++) {
    assert.ok(paints[i] > paints[i - 1], 'paint timestamps must strictly increase');
  }
});
