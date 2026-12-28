// Six fresh comparisons on the reference Mac and a one-pixel negative control.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { parseArgs } from 'node:util';
import { fileURLToPath } from 'node:url';

const { values: { bin, out } } = parseArgs({ options: {
  bin: { type: 'string' },
  out: { type: 'string' },
} });
if (process.platform !== 'darwin' || !bin || !out) {
  console.error('macOS: node strict.mjs --bin <krate-doc> --out <new directory>');
  process.exit(2);
}
const here = path.dirname(fileURLToPath(import.meta.url));
const cwd = path.resolve(here, '../../../..');
const binary = fs.realpathSync(bin);
const output = path.resolve(out);
fs.mkdirSync(path.dirname(output), { recursive: true });
fs.mkdirSync(output);

function check(executable, dest, list, scheme, env = process.env) {
  const args = [path.join(here, 'run.mjs'), '--bin', executable, '--out', dest,
    '--list', path.join(here, list), '--scheme', scheme, '--exact'];
  const run = spawnSync(process.execPath, args, { cwd, env, stdio: 'inherit' });
  if (run.error) throw run.error;
  return run.status;
}

function report(dir) {
  return JSON.parse(fs.readFileSync(path.join(dir, 'result.json'), 'utf8'));
}

const captures = [];
for (const scheme of ['light', 'dark']) {
  for (const list of ['paint.txt', 'text-macos.txt']) {
    assert.equal(check(binary, output, list, scheme), 0, scheme + ' ' + list);
  }
  for (const fixture of ['paint/chromium-paint.html@448x176',
    'text/chromium-text.html@448x192', 'text/chromium-coverage.html@448x192']) {
    const key = fixture + (scheme === 'dark' ? '+dark' : '');
    const { exact, pixels } = report(path.join(output, key));
    assert.equal(exact.pass, true);
    assert.equal(pixels.tolerance, 0);
    assert.equal(pixels.differing, 0);
    captures.push({ key, ...pixels });
  }
}

// Inject the control into the native renderer only. Both Chromium and
// pixdiff still go through exactly the same path as in a positive run.
const control = path.join(output, 'control');
fs.mkdirSync(control);
const css = path.join(control, 'control.css');
fs.writeFileSync(css, 'body::before { content:""; display:block; position:absolute; ' +
  'left:0; top:0; width:1px; height:1px; background:#feffff }\n');
const wrapper = path.join(control, 'layout.sh');
fs.writeFileSync(wrapper, `#!/bin/sh
if [ "$1" = layout ]; then
  set -- "$@" --extra-css "$CONTROL_CSS"
fi
exec "$KRATE_DOC" "$@"
`, { mode: 0o700 });
console.log('Negative control: expecting failure on one changed pixel.');
const status = check(wrapper, control, 'paint.txt', 'light',
  { ...process.env, KRATE_DOC: binary, CONTROL_CSS: css });
assert.equal(status, 1);
const key = 'paint/chromium-paint.html@448x176';
const dir = path.join(control, key);
const { exact, pixels } = report(dir);
assert.equal(exact.pass, false);
assert.equal(exact.reasons.length, 1);
assert.equal(pixels.tolerance, 0);
assert.equal(pixels.differing, 1);
const c = path.join(dir, 'c.png');
const k = path.join(dir, 'k.png');
assert.ok(fs.readFileSync(c).equals(fs.readFileSync(path.join(output, key, 'c.png'))));
const relaxed = JSON.parse(execFileSync(binary, ['pixdiff', c, k, '--tolerance', '1',
  '--side', path.join(dir, 'side.png')], { encoding: 'utf8' }));
assert.equal(relaxed.tolerance, 1);
assert.equal(relaxed.differing, 0);
const summary = { captures, control: { key, status, exact, pixels, relaxed } };
fs.writeFileSync(path.join(output, 'summary.json'), JSON.stringify(summary, null, 2) + '\n');
console.log('Six exact captures passed. The one-level change failed as expected.');
