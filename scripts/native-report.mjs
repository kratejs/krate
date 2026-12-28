// Produce a public-safe draft on stdout. Never copy arbitrary strings from logs.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { pathToFileURL } from 'node:url';

const targets = new Map([
  ['windows-x64', 172], ['macos-x64', 173], ['macos-arm64', 174], ['linux-x64-x11', 175],
]);
const states = ['passed', 'failed', 'blocked', 'measured', 'stopped'];
const fields = ['scale', 'display_hz', 'display_gap_p95_ms', 'frame_p95_ms', 'input_p95_ms',
  'startup_ms', 'rss_mib', 'working_set_mib', 'samples', 'elapsed_s', 'different_pixels'];
const stages = [
  'Host and build identity', 'Display timing', 'Alpha vs candidate · 1', 'Alpha vs candidate · 2',
  'Alpha vs candidate · 3', 'Window and system fonts', 'Runtime and saved data', 'Install and recovery',
  'Updates and rollback', 'Keyboard and focus', 'Chromium exact checks', 'CSS tiles and page rendering',
  'Scroll under memory pressure', 'Note reopen', 'Two-hour reliability',
];

function intel(run) {
  assert.ok(['complete', 'failures', 'incomplete', 'stopped'].includes(run.state), 'Use a finished run');
  assert.ok(['Diagnostics', 'Smoke test', 'Full suite'].includes(run.mode), 'Unknown run mode');
  assert.ok(Array.isArray(run.steps) && run.steps.length, 'Missing steps');
  const steps = run.steps.map(({ name, state }) => {
    assert.ok(stages.includes(name) && states.includes(state), 'Unknown or unfinished step');
    return { name, state };
  });
  const result = ['failed', 'stopped', 'blocked', 'measured'].find(s => steps.some(row => row.state === s)) ?? 'passed';
  const expected = { complete: ['passed', 'measured'], failures: ['failed'], incomplete: ['blocked'], stopped: ['stopped', 'failed'] };
  assert.ok(expected[run.state].includes(result), 'Inconsistent outcome');
  const { scale, median_hz, p95_gap_ms } = run.display ?? {};
  return {
    platform: 'macos-x64', os: run.host?.macos, sha: run.pin.sha,
    shell_sha256: run.pin.hashes.candidate.shell_sha256, backend: 'cpu',
    suite: 'intel', mode: run.mode, steps, result,
    native_intel: run.host?.native_intel === true,
    metrics: { elapsed_s: run.elapsed_s, scale, display_hz: median_hz, display_gap_p95_ms: p95_gap_ms },
  };
}

export function report(input, source, fromIntel = false) {
  const data = fromIntel ? intel(input) : input;
  const { platform, os, sha, shell_sha256, backend, suite, result } = data;
  assert.ok(['agent', 'human', 'ci'].includes(source), 'Specify agent, human or ci');
  assert.ok(targets.has(platform), 'Unknown platform');
  assert.ok(['cpu', 'webview', 'gpui'].includes(backend), 'Unknown backend');
  assert.ok(backend !== 'gpui' || platform === 'windows-x64', 'GPUI preview requires Windows x64');
  assert.ok(['intel', 'input', 'visual', 'smoke', 'performance', 'accessibility', 'install', 'update', 'reliability'].includes(suite), 'Unknown suite');
  assert.ok(fromIntel || suite !== 'intel', 'Use the Intel report format');
  assert.ok(data.metrics == null || (typeof data.metrics === 'object' && !Array.isArray(data.metrics)), 'Invalid metrics');
  assert.ok(states.includes(result), 'Unknown result');
  assert.match(sha, /^[a-f0-9]{40}$/);
  if (os !== undefined) assert.match(os, /^\d{1,5}(?:\.\d{1,6}){0,3}$/);
  if (shell_sha256 !== undefined) assert.match(shell_sha256, /^[a-f0-9]{64}$/);
  const metrics = {};
  for (const [key, value] of Object.entries(data.metrics ?? {})) {
    if (value === undefined) continue;
    assert.ok(fields.includes(key) && Number.isFinite(value) && value >= 0, 'Invalid metric or unit');
    metrics[key] = value;
  }
  const issue = backend === 'gpui' ? 183 : targets.get(platform);
  const summary = { schema: 1, source, platform, os, sha, shell_sha256, backend, suite, result, metrics };
  if (fromIntel) Object.assign(summary, { mode: data.mode, native_intel: data.native_intel, steps: data.steps });
  return ['### Native test · ' + platform + ' · ' + backend + ' · ' + result,
    'For #' + issue + ' · ' + source + ' observation only. No release sign-off.',
    '', '```json', JSON.stringify(summary, null, 2), '```'].join('\n');
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [source, format, file, ...rest] = process.argv.slice(2);
  try {
    assert.ok(['intel', 'json'].includes(format) && file && !rest.length);
    console.log(report(JSON.parse(readFileSync(file, 'utf8')), source, format === 'intel'));
  } catch {
    console.error('Check the report fields in TESTING.md. Usage: node scripts/native-report.mjs agent|human|ci json|intel FILE');
    process.exitCode = 1;
  }
}
