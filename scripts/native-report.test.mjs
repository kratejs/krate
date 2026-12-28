import assert from 'node:assert/strict';
import test from 'node:test';
import { report } from './native-report.mjs';

const input = { sha: 'a'.repeat(40), platform: 'windows-x64', backend: 'gpui', suite: 'input',
  result: 'failed', metrics: { input_p95_ms: 34 }, log: 'PRIVATE' };

test('route GPUI to its preview issue and discard unlisted fields', () => {
  const body = report(input, 'agent');
  assert.match(body, /#183/);
  assert.match(body, /"input_p95_ms": 34/);
  assert.doesNotMatch(body, /PRIVATE/);
  assert.match(report({ ...input, backend: 'cpu' }, 'ci'), /#172/);
});

test('reject untrusted strings, broken measurements and unsupported targets', () => {
  for (const change of [{ sha: 'bad' }, { platform: 'macos-x64' }, { os: '/home/private' },
    { metrics: { rss_mib: -1 } }, { metrics: { host: 12 } }, { metrics: { scale: Infinity } }]) {
    assert.throws(() => report({ ...input, ...change }, 'human'));
  }
});

test('summarize only finished Intel checks without host identity, logs or false passes', () => {
  const run = { mode: 'Smoke test', state: 'incomplete', host: { model: 'PRIVATE', native_intel: false },
    pin: { sha: input.sha, hashes: { candidate: { shell_sha256: 'b'.repeat(64) } } },
    display: { p95_gap_ms: 37 }, steps: [{ name: 'Display timing', state: 'blocked', note: 'PRIVATE' }] };
  const body = report(run, 'agent', true);
  assert.match(body, /#173/);
  assert.match(body, /"result": "blocked"/);
  assert.match(body, /"display_gap_p95_ms": 37/);
  assert.doesNotMatch(body, /PRIVATE|frame_p95_ms/);
  assert.throws(() => report({ ...run, state: 'running' }, 'agent', true));
  run.steps[0].state = 'measured';
  run.state = 'complete';
  assert.match(report(run, 'agent', true), /"result": "measured"/);
});
