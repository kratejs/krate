import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { ensureModuleTag, moduleTag, plan } from './go-module-tag.mjs';

test('moduleTag puts the release tag under the module directory', () => {
  assert.equal(moduleTag('packages/native', 'v0.5.1'), 'packages/native/v0.5.1');
  assert.equal(moduleTag('./packages/native/', 'v0.6.0-rc.2'), 'packages/native/v0.6.0-rc.2');
  assert.throws(() => moduleTag('packages/native', '0.5.1'), /not a release tag/);
  assert.throws(() => moduleTag('../native', 'v0.5.1'), /not a module directory/);
  assert.throws(() => moduleTag('', 'v0.5.1'), /not a module directory/);
});

test('plan creates a missing tag, skips one on the right commit and refuses one elsewhere', () => {
  const tag = 'packages/native/v1.0.0';
  assert.equal(plan({ tag, target: 'a', remote: null, local: null }).action, 'create-and-push');
  assert.equal(plan({ tag, target: 'a', remote: 'a', local: null }).action, 'skip');
  assert.equal(plan({ tag, target: 'a', remote: 'a', local: 'a' }).action, 'skip');
  assert.equal(plan({ tag, target: 'a', remote: null, local: 'a' }).action, 'push');
  assert.match(plan({ tag, target: 'a', remote: 'b', local: null }).error, /already exists on the remote on b, not on a/);
  assert.match(plan({ tag, target: 'a', remote: null, local: 'b' }).error, /already exists locally on b, not on a/);
  assert.match(plan({ tag, target: 'a', remote: 'a', local: 'b' }).error, /locally on b/);
});

// The cases below run against a throwaway bare repository standing in for
// origin, with an annotated release tag like the ones the release workflow is
// triggered by.

function sh(cwd, ...args) {
  const r = spawnSync('git', args, {
    cwd,
    encoding: 'utf8',
    env: { ...process.env, GIT_AUTHOR_NAME: 't', GIT_AUTHOR_EMAIL: 't@t', GIT_COMMITTER_NAME: 't', GIT_COMMITTER_EMAIL: 't@t', GIT_CONFIG_GLOBAL: '/dev/null', GIT_CONFIG_NOSYSTEM: '1' },
  });
  assert.equal(r.status, 0, `git ${args.join(' ')}: ${r.stderr}`);
  return r.stdout.trim();
}

function fixture(t) {
  const dir = mkdtempSync(join(tmpdir(), 'go-module-tag-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const origin = join(dir, 'origin.git');
  const work = join(dir, 'work');
  sh(dir, 'init', '-q', '--bare', origin);
  sh(dir, 'clone', '-q', origin, work);
  sh(work, 'config', 'user.name', 't');
  sh(work, 'config', 'user.email', 't@t');
  sh(work, 'config', 'tag.gpgSign', 'false');
  sh(work, 'config', 'commit.gpgSign', 'false');
  writeFileSync(join(work, 'a'), '1');
  sh(work, 'add', 'a');
  sh(work, 'commit', '-q', '-m', 'first');
  const first = sh(work, 'rev-parse', 'HEAD');
  writeFileSync(join(work, 'a'), '2');
  sh(work, 'commit', '-q', '-am', 'release');
  const release = sh(work, 'rev-parse', 'HEAD');
  sh(work, 'tag', '-a', '-m', 'v1.2.3', 'v1.2.3', release);
  sh(work, 'push', '-q', 'origin', 'HEAD', 'refs/tags/v1.2.3');
  const remoteTag = (tag) => sh(origin, 'for-each-ref', '--format=%(objectname) %(*objectname)', `refs/tags/${tag}`);
  return { work, origin, first, release, remoteTag };
}

const quiet = () => {};

test('a missing module tag is created on the release commit and pushed', (t) => {
  const f = fixture(t);
  const r = ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', expect: f.release, cwd: f.work, log: quiet });
  assert.deepEqual(r, { tag: 'packages/native/v1.2.3', target: f.release, action: 'create-and-push' });
  assert.equal(f.remoteTag('packages/native/v1.2.3'), f.release);
  // Re-running is a no-op.
  assert.equal(ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', cwd: f.work, log: quiet }).action, 'skip');
});

test('a module tag already on the release commit is left alone, from a fresh clone too', (t) => {
  const f = fixture(t);
  // Pushed by hand as an annotated tag, the way a backfill might be.
  sh(f.work, 'tag', '-a', '-m', 'native', 'packages/native/v1.2.3', f.release);
  sh(f.work, 'push', '-q', 'origin', 'refs/tags/packages/native/v1.2.3');
  sh(f.work, 'tag', '-d', 'packages/native/v1.2.3');
  const before = f.remoteTag('packages/native/v1.2.3');
  const r = ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', expect: f.release, cwd: f.work, log: quiet });
  assert.equal(r.action, 'skip');
  assert.equal(f.remoteTag('packages/native/v1.2.3'), before);
});

test('a module tag on another commit fails and is not moved', (t) => {
  const f = fixture(t);
  sh(f.work, 'tag', 'packages/native/v1.2.3', f.first);
  sh(f.work, 'push', '-q', 'origin', 'refs/tags/packages/native/v1.2.3');
  sh(f.work, 'tag', '-d', 'packages/native/v1.2.3');
  assert.throws(
    () => ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', cwd: f.work, log: quiet }),
    new RegExp(`already exists on the remote on ${f.first}, not on ${f.release}`),
  );
  assert.equal(f.remoteTag('packages/native/v1.2.3'), f.first);
});

test('a stale local module tag fails instead of being pushed', (t) => {
  const f = fixture(t);
  sh(f.work, 'tag', 'packages/native/v1.2.3', f.first);
  assert.throws(() => ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', cwd: f.work, log: quiet }), /already exists locally/);
  assert.equal(sh(f.origin, 'tag', '-l', 'packages/native/*'), '');
});

test('a release tag that is not on the expected commit fails before tagging', (t) => {
  const f = fixture(t);
  assert.throws(
    () => ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', expect: f.first, cwd: f.work, log: quiet }),
    /did the tag move/,
  );
  assert.throws(() => ensureModuleTag({ dir: 'packages/native', releaseTag: 'v9.9.9', cwd: f.work, log: quiet }), /does not exist/);
  assert.equal(sh(f.origin, 'tag', '-l', 'packages/native/*'), '');
});

test('a dry run checks but creates and pushes nothing', (t) => {
  const f = fixture(t);
  const r = ensureModuleTag({ dir: 'packages/native', releaseTag: 'v1.2.3', dryRun: true, cwd: f.work, log: quiet });
  assert.equal(r.action, 'dry-run');
  assert.equal(sh(f.work, 'tag', '-l', 'packages/native/*'), '');
  assert.equal(sh(f.origin, 'tag', '-l', 'packages/native/*'), '');
});
