// The native JS files are fragments of two strict functions. Lint them with
// the same parameters, declaration order and shared scope as the engine.
import { spawnSync } from 'node:child_process';
import { mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const root = resolve('crates/krate-script/src');
const rust = readFileSync(join(root, 'prelude.rs'), 'utf8');
const files = [...rust.matchAll(/include_str!\("(js\/[^"]+\.js)"\)/g)].map((m) => m[1]);
const wrappers = [...rust.matchAll(/format!\(\s*"([^"]+)",/g)].map((m) =>
  m[1].replaceAll('\\n', '\n').replaceAll('{{', '{').replaceAll('}}', '}')
);
const fragments = readdirSync(join(root, 'js')).filter((name) => name.endsWith('.js'));
if (files.length !== fragments.length || fragments.some((name) => !files.includes(`js/${name}`))) {
  throw new Error('Every native JavaScript fragment must be part of the prelude lint check.');
}
if (wrappers.length !== 2 || files.length < 2 || wrappers.some((s) => !s.includes('{}'))) {
  throw new Error('Unexpected prelude.rs layout. Check the native script wrappers.');
}

const dir = mkdtempSync(join(tmpdir(), 'krate-lint-'));
try {
  const units = [files.slice(0, -1), files.slice(-1)];
  for (const [i, unit] of units.entries()) {
    const body = unit.map((file) => readFileSync(join(root, file), 'utf8')).join('\n');
    // Export the installer so the expression has a consumer, as it does in Rust.
    const source = wrappers[i].replace('{}', () => body);
    writeFileSync(join(dir, i === 0 ? 'prelude.mjs' : 'animations.mjs'), `export const install = ${source};\n`);
  }
  const result = spawnSync(process.execPath, [resolve('node_modules/oxlint/bin/oxlint'),
    '--deny-warnings', '-c', resolve('.oxlintrc.json'), dir], { stdio: 'inherit' });
  if (result.error) throw result.error;
  process.exitCode = result.status ?? 1;
} finally {
  rmSync(dir, { recursive: true, force: true });
}
