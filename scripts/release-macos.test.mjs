import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { decide, pickRun } from './release-macos.mjs';

const done = { status: 'completed' };
const busy = { status: 'in_progress' };
const job = (conclusion) => ({ name: 'j', status: conclusion ? 'completed' : 'queued', conclusion });
const artifact = (name, expired = false) => ({ name, expired });

test('the first build with packages is used while the other still waits', () => {
  assert.deepEqual(decide(busy, [job('success'), job(null)], [artifact('platform-macos-x64')]), { action: 'use', artifact: 'platform-macos-x64' });
});

test('packages count even when the other build failed or the run was cancelled', () => {
  assert.equal(decide(done, [job('success'), job('failure')], [artifact('platform-macos-arm64')]).action, 'use');
  assert.equal(decide({ ...done, conclusion: 'cancelled' }, [job('cancelled')], [artifact('platform-macos-arm64')]).action, 'use');
});

test('a failed build waits for the other one', () => {
  assert.equal(decide(busy, [job('failure'), job(null)], []).action, 'wait');
  assert.equal(decide(undefined, [], []).action, 'wait');
});

test('builds without a runner are queued again, a real failure is not', () => {
  assert.equal(decide(done, [job('cancelled'), job('cancelled')], []).action, 'requeue');
  assert.equal(decide(done, [job('cancelled'), job('failure')], []).action, 'fail');
});

test('expired and unrelated artifacts do not count', () => {
  assert.equal(decide(busy, [], [artifact('platform-macos-x64', true), artifact('platform-linux-x64')]).action, 'wait');
});

test('only a run of this tag and commit counts', () => {
  const r = (over) => ({ id: 1, head_sha: 'a', head_branch: 'v1', event: 'push', ...over });
  assert.equal(pickRun([r({ head_sha: 'b' }), r({ head_branch: 'v2' })], 'a', 'v1'), undefined);
  assert.equal(pickRun([r({}), r({ id: 5 })], 'a', 'v1').id, 5);
});

test('queues again once per attempt, then reports the build that finished', async () => {
  let attempt = 1;
  let posts = 0;
  let polls = 0;
  const server = createServer((req, res) => {
    const send = (v) => res.end(JSON.stringify(v));
    if (req.method === 'POST') {
      posts++;
      res.statusCode = 201;
      return send({});
    }
    if (req.url.includes('/workflows/')) {
      // The new attempt shows up a poll after it was asked for.
      if (posts && ++polls > 2) attempt = 2;
      return send({ workflow_runs: [{ id: 7, head_sha: 'abc', head_branch: 'v1', event: 'push', run_attempt: attempt, status: attempt === 1 ? 'completed' : 'in_progress', html_url: 'u' }] });
    }
    if (req.url.includes('/jobs')) return send({ jobs: attempt === 1 ? [job('cancelled'), job('cancelled')] : [job('success'), job(null)] });
    return send({ artifacts: attempt === 1 ? [] : [artifact('platform-macos-x64')] });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const dir = mkdtempSync(join(tmpdir(), 'release-macos-'));
  const out = join(dir, 'out');
  try {
    const child = spawn(process.execPath, [fileURLToPath(new URL('./release-macos.mjs', import.meta.url))], {
      env: { ...process.env, GITHUB_TOKEN: 't', GITHUB_REPOSITORY: 'o/r', GITHUB_SHA: 'abc', GITHUB_REF_NAME: 'v1', GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`, GITHUB_OUTPUT: out, KRATE_MACOS_POLL_SEC: '0.02', KRATE_MACOS_TIMEOUT_MIN: '0.2' },
    });
    assert.equal(await new Promise((r) => child.on('close', r)), 0);
    assert.equal(posts, 1);
    assert.equal(readFileSync(out, 'utf8'), 'run_id=7\nartifact=platform-macos-x64\n');
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
