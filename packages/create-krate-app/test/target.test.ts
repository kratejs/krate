import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { mergeGitignore, planTarget } from '../src/target.js';

const here = dirname(fileURLToPath(import.meta.url));
const template = 'node_modules/\n\n# Build output\ndist/\n\n# Environment\n.env\n.env.*\n!.env.example\n\n.idea/\n.vscode/*\n!.vscode/settings.json\n';

describe('mergeGitignore', () => {
  it('adds only what is missing, below the existing lines', () => {
    expect(mergeGitignore('/node_modules\ncoverage\n.env\n.env.*\n!.env.example\n.idea\n.vscode/*\n!.vscode/settings.json\n', template)).toBe(
      '/node_modules\ncoverage\n.env\n.env.*\n!.env.example\n.idea\n.vscode/*\n!.vscode/settings.json\n\n# Build output\ndist/\n',
    );
  });

  it('is the same after a second run', () => {
    const once = mergeGitignore('coverage', template);
    expect(once.startsWith('coverage\n\nnode_modules/\n')).toBe(true);
    expect(mergeGitignore(once, template)).toBe(once);
  });

  it('keeps an exception after the pattern it belongs to', () => {
    const merged = mergeGitignore('!.env.example\n', template).split('\n');
    expect(merged.lastIndexOf('!.env.example')).toBeGreaterThan(merged.lastIndexOf('.env.*'));
  });

  it('adds nothing below a folder that is ignored already', () => {
    expect(mergeGitignore('.vscode/\n', template)).not.toContain('.vscode/*');
  });

  it('keeps CRLF line ends and fills an empty file', () => {
    const merged = mergeGitignore('coverage\r\n', template);
    expect(merged.replaceAll('\r\n', '')).not.toContain('\n');
    expect(mergeGitignore('', 'dist/\n')).toBe('dist/\n');
  });
});

describe('planTarget', () => {
  let dir: string;
  const files = () => new Map([['README.md', 'new'], ['.gitignore', 'dist/\n'], ['.vscode/settings.json', '{}\n'], ['src/a.ts', 'a']]);
  const put = (rel: string, text = '') => {
    mkdirSync(dirname(join(dir, rel)), { recursive: true });
    writeFileSync(join(dir, rel), text);
  };
  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'create-krate-target é '));
  });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  it('takes a missing and an empty folder', () => {
    expect(planTarget(join(dir, 'none'), files())).toEqual({ files: files(), kept: [], merged: [], problem: null });
    expect(planTarget(dir, files()).problem).toBeNull();
  });

  it('keeps what a new repository holds', () => {
    for (const rel of ['.git/HEAD', 'readme.rst', 'LICENSE', '.gitattributes', '.github/workflows/ci.yml', '.vscode/launch.json', '.idea/a.xml', '.DS_Store']) put(rel);
    put('.gitignore', 'coverage\n');
    const plan = planTarget(dir, files());
    expect(plan.problem).toBeNull();
    expect(plan.kept).toEqual(['readme.rst']);
    expect(plan.merged).toEqual(['.gitignore']);
    expect(plan.files.has('README.md')).toBe(false);
    expect(plan.files.get('.gitignore')).toBe('coverage\n\ndist/\n');
  });

  it('names a file it would overwrite', () => {
    put('.vscode/settings.json', '{"a":1}');
    expect(planTarget(dir, files()).problem).toContain('.vscode/settings.json');
    put('.vscode/settings.json', '{}\n');
    expect(planTarget(dir, files()).problem).toBeNull();
  });

  it('names a file in the place of a folder', () => {
    put('.vscode');
    expect(planTarget(dir, files()).problem).toContain('already has .vscode,');
  });

  it('refuses any other content', () => {
    put('notes.txt');
    put('index.html');
    expect(planTarget(dir, files()).problem).toContain('it holds index.html, notes.txt.');
  });
});

describe.each([['create-krate-app'], ['create-krate-docs']])('%s', (pkg) => {
  const cli = join(here, '..', '..', pkg, 'dist', 'index.js');

  it.skipIf(!existsSync(cli))('scaffolds into a fresh clone and refuses without writing', () => {
    const dir = mkdtempSync(join(tmpdir(), 'krate clone é '));
    const run = () => spawnSync(process.execPath, [cli, '.', '--skip-install', '--no-git'], { cwd: dir, encoding: 'utf-8', stdio: ['ignore', 'pipe', 'pipe'] });
    try {
      writeFileSync(join(dir, 'README.md'), 'mine\n');
      writeFileSync(join(dir, '.gitignore'), 'coverage\r\n');
      writeFileSync(join(dir, 'other.txt'), '');
      const refused = run();
      expect(refused.status).toBe(1);
      expect(refused.stderr).toContain('other.txt');
      expect(readdirSync(dir).sort()).toEqual(['.gitignore', 'README.md', 'other.txt']);

      rmSync(join(dir, 'other.txt'));
      const done = run();
      expect(done.stderr).toBe('');
      expect(done.status).toBe(0);
      expect(done.stdout).not.toContain('  cd ');
      expect(readFileSync(join(dir, 'README.md'), 'utf-8')).toBe('mine\n');
      expect(readFileSync(join(dir, '.gitignore'), 'utf-8')).toMatch(/^coverage\r\n\r\n# Dependencies\r\nnode_modules\/\r\n/);
      expect(existsSync(join(dir, 'package.json'))).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});
