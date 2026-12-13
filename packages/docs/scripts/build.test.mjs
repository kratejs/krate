import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import test from 'node:test';
import { frontmatter } from '../../../scripts/krate-docs-files.mjs';
import { checkBuilt, renderIndexes } from './build.mjs';

test('frontmatter reads quoted and bare values', () => {
  const fm = frontmatter('---\ntitle: "A: b"\ndescription: Plain text.\norder: 1\n---\n# x\n');
  assert.deepEqual(fm, { title: 'A: b', description: 'Plain text.' });
  assert.deepEqual(frontmatter('# no frontmatter'), { title: '', description: '' });
});

test('renderIndexes lists every page under its section', () => {
  const pages = [
    { rel: 'index.md', section: 'Overview', title: 'Home', description: 'Start.' },
    { rel: 'features/a.md', section: 'Features', title: 'A', description: '' },
  ];
  const { index, llms } = renderIndexes(pages, '1.2.3');
  assert.match(index, /- \[Home\]\(\.\/docs\/index\.md\): Start\./);
  assert.match(index, /## Features\n\n- \[A\]\(\.\/docs\/features\/a\.md\)\n/);
  assert.match(llms, /^# Krate docs\n/);
});

test('checkBuilt fails on an empty docs directory', () => {
  const dir = mkdtempSync(join(import.meta.dirname, '..', '.test-'));
  try {
    assert.ok(checkBuilt(dir).length >= 2);
    mkdirSync(join(dir, 'docs'));
    assert.ok(checkBuilt(dir).some((p) => p.includes('no Markdown')));
    writeFileSync(join(dir, 'docs', 'a.md'), '# a');
    writeFileSync(join(dir, 'INDEX.md'), '');
    writeFileSync(join(dir, 'llms.txt'), '');
    assert.deepEqual(checkBuilt(dir), []);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});
