import assert from 'node:assert/strict';
import test from 'node:test';
import { checkSigningRun } from './native-sign-ref.mjs';

for (const [os, name, pkg] of [['linux', 'linux', 'core-linux-x64'], ['win32', 'windows', 'core-win32-x64']]) {
  test('disposable signatures require the correct ' + name + ' rehearsal', () => {
    const env = {
      GITHUB_ACTIONS: 'true', GITHUB_REPOSITORY: 'kratejs/krate', GITHUB_EVENT_NAME: 'push',
      GITHUB_REF_TYPE: 'branch', GITHUB_REF_NAME: 'qa/native-almost-2026122101',
      PKG: pkg, CANDIDATE_VERSION: '0.0.0-dry.2026122101',
    };
    for (const ref of [env.GITHUB_REF_NAME, 'qa/native-sign-' + name, 'qa/native-sign-almost-2026122101']) {
      checkSigningRun(os, { ...env, GITHUB_REF_NAME: ref });
    }
    for (const bad of [
      { GITHUB_ACTIONS: '' }, { GITHUB_REPOSITORY: 'fork/krate' }, { GITHUB_EVENT_NAME: 'pull_request' },
      { GITHUB_REF_TYPE: 'tag' }, { GITHUB_REF_NAME: 'main' }, { GITHUB_REF_NAME: 'qa/native-almost-' },
      { GITHUB_REF_NAME: 'qa/native-sign-' + (os === 'linux' ? 'windows' : 'linux') },
      { GITHUB_REF_NAME: env.GITHUB_REF_NAME + '/extra' }, { PKG: 'core-darwin-x64' },
      { CANDIDATE_VERSION: '0.0.0-dry.2026122201' }, { CANDIDATE_VERSION: '1.0.0' },
    ]) assert.throws(() => checkSigningRun(os, { ...env, ...bad }), assert.AssertionError);
    assert.throws(() => checkSigningRun('darwin', env), assert.AssertionError);
  });
}
