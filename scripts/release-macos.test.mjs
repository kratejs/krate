import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { decide, title } from './release-macos.mjs';

const done = { status: 'completed' };
const busy = { status: 'in_progress' };
const job = (conclusion) => ({ name: 'j', status: conclusion ? 'completed' : 'queued', conclusion });
const artifact = (name, expired = false) => ({ name, expired });
const arm = 'platform-core-darwin-arm64--core-darwin-arm64';
const intel = 'platform-core-darwin-x64--core-darwin-x64';
const intelByArm = 'platform-core-darwin-x64--core-darwin-arm64';

test('both packages are needed, from whichever Mac built them', () => {
  assert.deepEqual(decide(busy, [], [artifact(intel), artifact(arm)]), { action: 'use', artifacts: [arm, intel] });
  assert.deepEqual(decide(busy, [job(null)], [artifact(arm), artifact(intelByArm)]), { action: 'use', artifacts: [arm, intelByArm] });
  assert.equal(decide(busy, [job('success'), job(null)], [artifact(arm)]).action, 'wait');
  assert.equal(decide(busy, [], [artifact(arm), artifact(intel, true)]).action, 'wait');
});

test('packages count when the run was cancelled or a build failed', () => {
  assert.equal(decide(done, [job('success'), job('failure')], [artifact(arm), artifact(intelByArm)]).action, 'use');
});

test('a failed build waits for the Mac that may still build both', () => {
  assert.equal(decide(busy, [job('failure'), job(null)], []).action, 'wait');
  assert.equal(decide(busy, [job('failure'), job('failure')], []).action, 'fail');
  assert.equal(decide(done, [job('failure'), job('success')], [artifact(arm)]).action, 'fail');
});

test('builds without a Mac are queued again, a run that is not there is started', () => {
  assert.equal(decide(done, [job('cancelled'), job('cancelled')], []).action, 'requeue');
  assert.equal(decide(done, [job('success'), job('cancelled')], [artifact(arm)]).action, 'requeue');
  assert.equal(decide(undefined, [], []).action, 'start');
});

test('starts its own run once, queues it again once per attempt, then reports the packages', async () => {
  let attempt = 0;
  const posts = [];
  let polls = 0;
  const server = createServer((req, res) => {
    const send = (v) => res.end(JSON.stringify(v));
    if (req.method === 'POST') {
      let body = '';
      req.on('data', (c) => (body += c));
      return req.on('end', () => {
        posts.push([req.url.split('/actions/')[1], body && JSON.parse(body)]);
        polls = 0;
        res.statusCode = 204;
        res.end();
      });
    }
    if (req.url.includes('/workflows/')) {
      // What was asked for shows up some polls later.
      if (posts.length > attempt && ++polls > 2) attempt = posts.length;
      const other = { id: 6, display_title: title('1'), status: 'completed', run_attempt: 1, html_url: 'other' };
      const run = { id: 7, display_title: title('42'), run_attempt: attempt, status: attempt === 1 ? 'completed' : 'in_progress', html_url: 'u' };
      return send({ workflow_runs: attempt ? [other, run] : [other] });
    }
    if (req.url.includes('/jobs')) return send({ jobs: attempt === 1 ? [job('cancelled'), job('cancelled')] : [job('success'), job(null)] });
    return send({ artifacts: attempt < 2 ? [] : [artifact(arm), artifact(intelByArm)] });
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const dir = mkdtempSync(join(tmpdir(), 'release-macos-'));
  const out = join(dir, 'out');
  try {
    const child = spawn(process.execPath, [fileURLToPath(new URL('./release-macos.mjs', import.meta.url))], {
      env: { ...process.env, GITHUB_TOKEN: 't', GITHUB_REPOSITORY: 'o/r', GITHUB_SHA: 'abc', GITHUB_REF_NAME: 'rust', GITHUB_RUN_ID: '42', VERSION: '1.0.0', GITHUB_API_URL: `http://127.0.0.1:${server.address().port}`, GITHUB_OUTPUT: out, KRATE_MACOS_POLL_SEC: '0.02', KRATE_MACOS_TIMEOUT_MIN: '0.5' },
    });
    assert.equal(await new Promise((r) => child.on('close', r)), 0);
    assert.deepEqual(posts, [
      ['workflows/release-macos.yml/dispatches', { ref: 'rust', inputs: { release: '42', sha: 'abc', version: '1.0.0' } }],
      ['runs/7/rerun-failed-jobs', ''],
    ]);
    assert.equal(readFileSync(out, 'utf8'), `run_id=7\nartifacts=${JSON.stringify([arm, intelByArm])}\n`);
  } finally {
    server.close();
    rmSync(dir, { recursive: true, force: true });
  }
});
