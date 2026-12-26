import assert from 'node:assert/strict';
import { test } from 'node:test';
import { areasOf, covering, markOf, scope } from './ci-scope.mjs';

const TREE = 'a'.repeat(40);

test('text runs none of the compiler', () => {
  const text = ['README.md', 'packages/core/README.md', 'packages/web/src/content/docs/cli.md', '.github/ISSUE_TEMPLATE/bug.yml'];
  assert.deepEqual(areasOf('rust-ci', text), []);
  assert.deepEqual(areasOf('ci', text), []);
});

test('the diagnostics page is compared with the compiler', () => {
  assert.deepEqual(areasOf('rust-ci', ['packages/web/src/content/docs/reference/diagnostics.md']), ['compiler']);
});

test('a README that is a fixture or a template is not text', () => {
  assert.deepEqual(areasOf('rust-ci', ['packages/create-krate-app/templates/base/README.md']), ['compiler']);
  assert.deepEqual(areasOf('ci', ['crates/krate-build/tests/fixtures/a/README.md']), ['install']);
});

test('the release scripts are tested by ci alone', () => {
  assert.deepEqual(areasOf('rust-ci', ['scripts/release-notes.mjs', '.github/workflows/release.yml']), []);
  assert.deepEqual(areasOf('ci', ['scripts/release-notes.mjs']), ['install']);
});

test('the compiler and the window layer apart, and what both use', () => {
  assert.deepEqual(areasOf('rust-ci', ['crates/krate-serve/src/lib.rs', 'README.md']), ['compiler']);
  assert.deepEqual(areasOf('rust-ci', ['crates/krate-native-platform/src/lib.rs']), ['native']);
  for (const file of ['Cargo.lock', 'crates/krate-diag/src/lib.rs', 'crates/krate-native-proto/src/lib.rs', 'crates/krate-shell/tests/gohost/go.mod', 'packages/native/sdk/ids.json', 'packages/compiler/go.mod', '.github/workflows/rust-ci.yml', 'scripts/ci-fetch.sh', 'something-new']) {
    assert.deepEqual(areasOf('rust-ci', [file]), ['compiler', 'native'], file);
  }
});

test('an unknown list of files runs everything', () => {
  assert.deepEqual(areasOf('rust-ci', undefined), ['compiler', 'native']);
});

test('a run with more areas stands for one with fewer', () => {
  assert.deepEqual(covering(['a', 'b'], ['b']), [['b'], ['a', 'b']]);
  assert.equal(covering(['a', 'b'], []).length, 4);
});

function api({ passed = { head_sha: 'old' }, files = ['crates/krate-serve/src/lib.rs'], marks = {}, runs = {}, compare = 'ahead' }) {
  return async (path) => {
    const list = files.map((f) => (typeof f === 'string' ? { filename: f } : f));
    if (path.startsWith('/pulls/')) return list;
    if (path.includes('/workflows/')) return { workflow_runs: passed ? [passed] : [] };
    if (path.startsWith('/compare/')) return { status: compare, files: list };
    if (path.startsWith('/actions/artifacts')) return { artifacts: marks[new URL(`http://x${path}`).searchParams.get('name')] ?? [] };
    const run = runs[path.split('/').at(-1)];
    if (run) return run;
    throw new Error(path);
  };
}
const push = { workflow: 'rust-ci', event: 'push', branch: 'rust', sha: 'new', tree: TREE };
const good = { event: 'pull_request', conclusion: 'success', path: '.github/workflows/rust-ci.yml', html_url: 'run' };
const mark = (areas) => ({ [markOf('rust-ci', areas, TREE)]: [{ expired: false, workflow_run: { id: 7, repository_id: 1, head_repository_id: 1 } }] });

test('a pull request leaves a mark with what it runs', async () => {
  const got = await scope({ ...push, event: 'pull_request', pull: 5, call: api({}) });
  assert.deepEqual(got, { areas: ['compiler'], mark: `tested.rust-ci.compiler.${TREE}` });
});

test('a push is not run again when a pull request passed with the same files', async () => {
  assert.deepEqual(await scope({ ...push, call: api({ marks: mark(['compiler', 'native']), runs: { 7: good } }) }), { areas: [], reused: 'run' });
  assert.deepEqual(await scope({ ...push, call: api({ marks: mark(['compiler']), runs: { 7: good } }) }), { areas: [], reused: 'run' });
});

test('a run that did not pass, did less or came from a fork does not count', async () => {
  const areas = ['compiler'];
  for (const run of [{ conclusion: 'cancelled' }, { conclusion: null }, { event: 'push' }, { path: '.github/workflows/other.yml' }]) {
    assert.deepEqual(await scope({ ...push, call: api({ marks: mark(areas), runs: { 7: { ...good, ...run } } }) }), { areas });
  }
  assert.deepEqual(await scope({ ...push, call: api({ marks: mark(['native']), runs: { 7: good } }) }), { areas });
  const fork = mark(areas);
  Object.values(fork)[0][0].workflow_run.head_repository_id = 2;
  assert.deepEqual(await scope({ ...push, call: api({ marks: fork, runs: { 7: good } }) }), { areas });
});

test('text on top of a commit that failed still runs what failed', async () => {
  // The last commit that passed is older, so the files since then are compared.
  const files = ['README.md', 'crates/krate-serve/src/lib.rs'];
  const text = mark([]);
  assert.deepEqual(await scope({ ...push, call: api({ files, marks: text, runs: { 7: good } }) }), { areas: ['compiler'] });
});

test('a push with nothing to compare with runs everything', async () => {
  const areas = ['compiler', 'native'];
  assert.deepEqual(await scope({ ...push, call: api({ passed: null }) }), { areas });
  assert.deepEqual(await scope({ ...push, call: api({ compare: 'diverged' }) }), { areas });
  assert.deepEqual(await scope({ ...push, call: api({ files: new Array(300).fill('README.md') }) }), { areas });
});

test('a file moved out of the compiler counts', async () => {
  const files = [{ filename: 'docs/a.md', previous_filename: 'crates/krate-serve/a.md' }];
  assert.deepEqual((await scope({ ...push, call: api({ files }) })).areas, ['compiler']);
});

test('a run started by hand runs everything', async () => {
  assert.deepEqual(await scope({ ...push, event: 'workflow_dispatch', call: api({}) }), { areas: ['compiler', 'native'] });
});
