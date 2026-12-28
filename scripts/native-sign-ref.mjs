import assert from 'node:assert/strict';

export function checkSigningRun(platform, env) {
  assert.equal(env.GITHUB_ACTIONS, 'true');
  assert.equal(env.GITHUB_REPOSITORY, 'kratejs/krate');
  assert.equal(env.GITHUB_EVENT_NAME, 'push');
  assert.equal(env.GITHUB_REF_TYPE, 'branch');
  assert.ok(platform === 'win32' || platform === 'linux');
  const win = platform === 'win32';
  assert.equal(env.PKG, win ? 'core-win32-x64' : 'core-linux-x64');
  const ref = env.GITHUB_REF_NAME;
  if (ref === (win ? 'qa/native-sign-windows' : 'qa/native-sign-linux')) return;
  const match = /^qa\/native-(?:sign-)?almost-([0-9]{10,14})$/.exec(ref);
  assert.ok(match, 'expected a signing or numbered native QA branch');
  assert.equal(env.CANDIDATE_VERSION, '0.0.0-dry.' + match[1]);
}
