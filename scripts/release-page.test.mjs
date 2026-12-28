import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { errorLines } from './release-github.mjs';
import { change, listed, previousTag, renderNotes, sections, unwrapped } from './release-notes.mjs';
import { plan } from './release-plan.mjs';
import { duration, renderSummary, state } from './release-summary.mjs';

const changelog = `# Changelog

Intro.

## 0.7.0-alpha.8 (2026-12-26)

Fixes for
a large app.

### Fixed

- One entry that is
  wrapped.
- Another.

## 0.7.0-alpha.7 (2026-12-25)

Old.
`;

test('the version, date and text of each release are read from the changelog', () => {
  const [top, old] = sections(changelog);
  assert.equal(top.version, '0.7.0-alpha.8');
  assert.equal(top.date, '2026-12-26');
  assert.ok(top.body.startsWith('Fixes for') && !top.body.includes('Old.'));
  assert.equal(old.version, '0.7.0-alpha.7');
  assert.deepEqual(sections('## Unreleased\n\n- x\n').map((s) => [s.version, s.date]), [['Unreleased', undefined]]);
});

test('the changelog of this repository can be read', () => {
  const all = sections(readFileSync(join(import.meta.dirname, '..', 'CHANGELOG.md'), 'utf8'));
  assert.ok(all.length > 10);
  assert.ok(all.every((s) => s.version && s.body));
});

test('a release takes its version from the changelog, a dry run has one of its own', () => {
  const o = { changelog, branch: 'dev', dry: false, run: '12' };
  assert.deepEqual(plan(o), { release: '0.7.0-alpha.8', version: '0.7.0-alpha.8', dist_tag: 'alpha', prerelease: true });
  assert.deepEqual(plan({ ...o, dry: true, branch: 'x' }), { release: '0.7.0-alpha.8', version: '0.0.0-dry.12', dist_tag: 'dry', prerelease: true });
  assert.equal(plan({ ...o, changelog: '## 0.4.1 (2026-01-01)\n\nx', latest: () => '0.6.0' }).dist_tag, 'latest-0.4');
});

test('a run that cannot be a release ends before anything is built', () => {
  const o = { changelog, branch: 'dev', dry: false, run: '1' };
  assert.equal(plan({ ...o, branch: 'main' }).release, '0.7.0-alpha.8');
  assert.throws(() => plan({ ...o, branch: 'rust' }), /starts from dev or main/);
  assert.throws(() => plan({ ...o, branch: 'feat/x' }), /starts from dev or main/);
  assert.throws(() => plan({ ...o, tagged: 'abc' }), /released already/);
  assert.throws(() => plan({ ...o, changelog: '## Unreleased\n\n- x' }), /Unreleased/);
  assert.throws(() => plan({ ...o, changelog: '## 0.7.0\n\n- x' }), /no date/);
});

test('a wrapped entry becomes one line, code and tables stay', () => {
  assert.equal(unwrapped('a\nb\n\n- c\n  d\n- e'), 'a b\n\n- c d\n- e');
  assert.equal(unwrapped('```sh\na\nb\n```\n| x |\n|---|'), '```sh\na\nb\n```\n| x |\n|---|');
});

test('a release is compared with the one before it, a stable one with the last stable one', () => {
  const tags = ['v0.5.1', 'v0.6.0', 'v0.7.0-alpha.2', 'v0.7.0-alpha.10', 'v0.7.0-alpha.9', 'packages/native/v9.0.0', 'v0.8.0'];
  assert.equal(previousTag('0.7.0-alpha.11', tags), 'v0.7.0-alpha.10');
  assert.equal(previousTag('0.7.0-alpha.10', tags), 'v0.7.0-alpha.9');
  assert.equal(previousTag('0.7.0', tags), 'v0.6.0');
  assert.equal(previousTag('0.1.0', tags), undefined);
});

const notes = (over) =>
  renderNotes({
    release: '0.7.0-alpha.8',
    version: '0.7.0-alpha.8',
    tag: 'alpha',
    body: sections(changelog)[0].body,
    previous: 'v0.7.0-alpha.7',
    packages: listed(['@krate/core-linux-x64', '@krate/runtime', '@krate/core']),
    sizes: { 'core-linux-x64': { packed: 65_400_000 }, 'core-linux-x64-musl': { packed: 1_000_000 } },
    before: { 'core-linux-x64': 65_100_000 },
    commits: [{ sha: 'a'.repeat(40), subject: 'fix: x' }],
    ...over,
  });

test('the release page has the changelog, how to install it, and one line per package', () => {
  const page = notes({});
  const at = (text) => {
    assert.ok(page.includes(text), `${text} in\n${page}`);
    return page.indexOf(text);
  };
  assert.ok(at('Fixes for a large app.') < at('npm install @krate/core@alpha'));
  assert.ok(at('npm install') < at('- One entry that is wrapped.'));
  at('| Linux x64 | 65.4 MB | +0.3 |');
  at('| Linux x64 (Alpine) | 1.0 MB |  |');
  const lines = page.split('\n').filter((l) => l.startsWith('- [`'));
  assert.deepEqual(lines.map((l) => /`([^`]+)`/.exec(l)[1]), ['@krate/core', '@krate/runtime', '@krate/core-linux-x64']);
  at('<summary>1 commit</summary>');
  at('/compare/v0.7.0-alpha.7...v0.7.0-alpha.8)');
  assert.ok(!/go get|packages\/compiler/.test(page));
});

test('a stable release installs without a tag, and a page without sizes has no table', () => {
  const page = notes({ tag: 'latest', sizes: {}, previous: undefined, commits: [] });
  assert.ok(page.includes('npm install @krate/core\n'));
  assert.ok(!page.includes('### Platforms') && !page.includes('Full diff'));
});

test('sizes are compared in MB', () => {
  assert.equal(change(65_400_000, 55_000_000), '+10.4');
  assert.equal(change(1_000_000, 2_250_000), '-1.3');
  assert.equal(change(1_000_000, 1_010_000), 'same');
  assert.equal(change(1_000_000, undefined), '');
});

const summary = (over) =>
  renderSummary({ release: '1.0.0-rc.1', version: '1.0.0-rc.1', tag: 'rc', dry: false, seconds: 1740, total: 26, onNpm: 26, failures: [], steps: [{ name: 'Publish', state: 'x' }], sizes: {}, before: {}, latest: '0.9.0', ...over });
const failure = { job: 'Build Windows x64', step: 'Build', url: 'https://x/y', lines: ['error: ```'] };

test('the summary says what is on npm', () => {
  const ok = summary({});
  assert.match(ok, /^# Krate 1\.0\.0-rc\.1 is on npm/);
  assert.match(ok, /Released in 29 min/);
  assert.match(ok, /`latest` stays on 0\.9\.0/);
  assert.match(summary({ onNpm: 0, failures: [failure] }), /was not released[\s\S]*Nothing was published[\s\S]*Build Windows x64[\s\S]*What to do/);
  assert.match(summary({ onNpm: 20, failures: [failure] }), /20 of 26 packages are on npm[\s\S]*Re-run the failed jobs/);
  assert.match(summary({ onNpm: 26, failures: [failure] }), /is on npm, but a check after it failed/);
  assert.match(summary({ onNpm: 0, why: 'The run was cancelled.' }), /was not released[\s\S]*The run was cancelled/);
  assert.match(summary({ dry: true, onNpm: 0 }), /^# Dry run of 1\.0\.0-rc\.1[\s\S]*Nothing was published/);
});

test('durations and jobs are said in words', () => {
  assert.deepEqual([20, 90, 1740, 3840].map(duration), ['under a minute', '2 min', '29 min', '1 h 4 min']);
  const job = (conclusion) => ({ status: 'completed', conclusion, started_at: '2026-01-01T00:00:00Z', completed_at: '2026-01-01T00:05:00Z' });
  assert.deepEqual(['success', 'failure', 'cancelled', 'skipped'].map((c) => state(job(c))), ['\u2713 5 min', '\u2717 failed after 5 min', 'stopped', 'not started']);
});

test('the lines before the first error of a log say what failed', () => {
  const log = ['2026-01-01T00:00:00.1Z ##[endgroup]', '2026-01-01T00:00:01.1Z \u001B[31mno space\u001B[0m', '2026-01-01T00:00:02.1Z ', '2026-01-01T00:00:03.1Z ##[error]Process completed with exit code 1.', '2026-01-01T00:00:04.1Z after'].join('\n');
  assert.deepEqual(errorLines(log), ['no space']);
  assert.deepEqual(errorLines('2026-01-01T00:00:03.1Z ##[error]The operation was canceled.'), ['The operation was canceled.']);
  assert.deepEqual(errorLines('fine'), []);
});
