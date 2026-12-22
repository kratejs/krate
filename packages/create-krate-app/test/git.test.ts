import { spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { setUpGit } from '../src/git.js';

const hasGit = spawnSync('git', ['--version']).status === 0;

describe.skipIf(!hasGit)('setUpGit', () => {
  let top: string;
  let project: string;
  const git = (dir: string, ...args: string[]) => spawnSync('git', args, { cwd: dir, encoding: 'utf-8' });

  beforeEach(() => {
    top = mkdtempSync(join(realpathSync.native(tmpdir()), 'create-krate-git é '));
    project = join(top, 'my app');
    mkdirSync(project);
    writeFileSync(join(project, 'a.txt'), 'a\n');
    // Only the settings of this file count, not the machine's.
    writeFileSync(join(top, 'gitconfig'), '[user]\n\tname = Test\n\temail = test@example.com\n[commit]\n\tgpgsign = false\n');
    vi.stubEnv('GIT_CONFIG_GLOBAL', join(top, 'gitconfig'));
    vi.stubEnv('GIT_CONFIG_NOSYSTEM', '1');
    // The temp folder may itself be in a repository.
    vi.stubEnv('GIT_CEILING_DIRECTORIES', dirname(top));
    for (const name of ['GIT_AUTHOR_NAME', 'GIT_AUTHOR_EMAIL', 'GIT_COMMITTER_NAME', 'GIT_COMMITTER_EMAIL', 'EMAIL']) vi.stubEnv(name, undefined);
  });

  afterEach(() => {
    vi.unstubAllEnvs();
    rmSync(top, { recursive: true, force: true, maxRetries: 5 });
  });

  it('commits a new project', () => {
    expect(setUpGit(project)).toEqual({ committed: true, note: '' });
    expect(git(project, 'log', '--format=%s').stdout.trim()).toBe('Initial commit');
    expect(git(project, 'status', '--porcelain').stdout).toBe('');
  });

  it('creates no repository inside another one', () => {
    git(top, 'init', '--quiet');
    const res = setUpGit(project);
    expect(res.committed).toBe(false);
    expect(res.note).toContain('inside the git repository at');
    expect(existsSync(join(project, '.git'))).toBe(false);
  });

  it('creates none inside a linked worktree', () => {
    const main = join(top, 'main');
    mkdirSync(main);
    git(main, 'init', '--quiet');
    git(main, 'commit', '--quiet', '--allow-empty', '-m', 'x');
    expect(git(main, 'worktree', 'add', '--quiet', join(top, 'tree')).status).toBe(0);
    const inTree = join(top, 'tree', 'app');
    mkdirSync(inTree);
    expect(setUpGit(inTree).note).toContain('inside the git repository at');
    expect(existsSync(join(inTree, '.git'))).toBe(false);
  });

  it('leaves the repository of the folder itself alone', () => {
    git(project, 'init', '--quiet');
    expect(setUpGit(project).committed).toBe(false);
    expect(git(project, 'log').status).not.toBe(0);
  });

  it('ignores the repository a hook points at', () => {
    vi.stubEnv('GIT_DIR', join(top, 'elsewhere'));
    expect(setUpGit(project).committed).toBe(true);
    expect(existsSync(join(project, '.git'))).toBe(true);
  });

  it('says how to set a missing name and email', () => {
    writeFileSync(join(top, 'gitconfig'), '[user]\n\tuseConfigOnly = true\n');
    const res = setUpGit(project);
    expect(res.committed).toBe(false);
    expect(res.note).toContain('git config --global user.email');
    expect(existsSync(join(project, '.git'))).toBe(true);
  });

  it('passes on what a hook said', () => {
    const hooks = join(top, 'hooks');
    mkdirSync(hooks);
    writeFileSync(join(hooks, 'pre-commit'), '#!/bin/sh\necho "no commits on Friday" >&2\nexit 1\n');
    chmodSync(join(hooks, 'pre-commit'), 0o755);
    git(top, 'config', '--global', 'core.hooksPath', hooks);
    const res = setUpGit(project);
    expect(res.committed).toBe(false);
    expect(res.note).toContain('no commits on Friday');
    expect(res.note).toContain('git commit -m "Initial commit"');
  });

  it('does without git', () => {
    vi.stubEnv('PATH', top);
    vi.stubEnv('Path', top);
    expect(setUpGit(project).note).toContain('git is not installed');
  });
});
