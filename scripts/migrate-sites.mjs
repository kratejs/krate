// Run with a CLI path and a directory of unpacked upstream archives named
// below. Use isolated, trusted fixtures. Migration can evaluate Next config.
// Do not install dependencies or run app build commands in this control.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { cpSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';

const projects = [
  ['blog', 'timlrx/tailwind-nextjs-starter-blog', 'b45bef66'],
  ['dashboard', 'vercel/next-learn', 'bb255844', 'dashboard/final-example'],
  ['saas', 'nextjs/saas-starter', '6e33e58b'],
  ['landing', 'Skolaczk/next-starter', 'a4d25f24'],
  ['event', 'vercel/virtual-event-starter-kit', '52db0ef6'],
  ['nextly', 'web3templates/nextly-template', '97b3fe2b'],
  ['commerce', 'vercel/commerce', 'f7521d57'],
  ['portfolio', 'vercel/nextjs-portfolio-starter', '90cfee0f'],
  ['nextra', 'shuding/nextra-docs-template', '7178f367'],
  ['taxonomy', 'shadcn-ui/taxonomy', '298a8857'],
];

function snapshot(dir, files = new Map(), prefix = '') {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.name === '.krate') continue;
    const file = join(dir, entry.name);
    const key = join(prefix, entry.name);
    if (entry.isDirectory()) snapshot(file, files, key);
    else {
      assert.ok(entry.isFile(), key);
      files.set(key, createHash('sha256').update(readFileSync(file)).digest('hex'));
    }
  }
  return files;
}

const [, , candidate, sources] = process.argv;
assert.ok(candidate && sources, 'Usage: node scripts/migrate-sites.mjs <krate-rs> <archives>');
for (const [name, repo, revision, subdir = ''] of projects) {
  const temp = mkdtempSync(join(tmpdir(), 'krate-migration-'));
  try {
    const cwd = join(temp, 'app');
    const copy = join(temp, 'patch');
    cpSync(join(sources, name, subdir), cwd, {
      recursive: true,
      filter: file => !/(^|[/\\])(node_modules|\.git|\.krate)$/.test(file),
    });
    const run = (...args) => execFileSync(resolve(candidate), ['migrate', ...args], {
      cwd, maxBuffer: 128 * 1024 * 1024,
    });
    const before = snapshot(cwd);
    const plan = JSON.parse(run('.', '--offline', '--json'));
    assert.ok(plan.routes.length > 0);
    const input = run('nextjs', '.', '--offline', '--diff');
    assert.deepEqual(snapshot(cwd), before);
    cpSync(cwd, copy, { recursive: true });
    execFileSync('git', ['apply', '--whitespace=nowarn', '-'], { cwd: copy, input });
    run('nextjs', '.', '--offline', '--apply', '--force', '--json');
    assert.deepEqual(snapshot(cwd), snapshot(copy));
    const [backup] = JSON.parse(run('backups', '.', '--json'));
    assert.equal(backup.routes.length, plan.routes.length);
    run('rollback', '--latest', '.');
    assert.deepEqual(snapshot(cwd), before);
    console.log(`${repo} (expected ${revision}) passed for ${plan.routes.length} routes`);
  } finally {
    rmSync(temp, { recursive: true, force: true });
  }
}
