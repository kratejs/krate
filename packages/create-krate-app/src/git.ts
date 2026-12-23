// The git step: a repository and a first commit for a new project.
import { spawnSync } from 'node:child_process';

export interface GitResult {
  /** True when the project has a repository of its own with a first commit. */
  committed: boolean;
  /** What to tell the user; empty when there is nothing to say. */
  note: string;
}

// Set inside a git hook, where they would point git at the outer repository.
const REPO_ENV = ['GIT_DIR', 'GIT_WORK_TREE', 'GIT_INDEX_FILE', 'GIT_PREFIX', 'GIT_COMMON_DIR'];

function gitEnv(): NodeJS.ProcessEnv {
  const env = { ...process.env };
  for (const name of REPO_ENV) delete env[name];
  return env;
}

function git(dir: string, args: string[], env = gitEnv()) {
  const res = spawnSync('git', args, { cwd: dir, encoding: 'utf-8', env, stdio: ['ignore', 'pipe', 'pipe'] });
  return { ok: res.status === 0, missing: (res.error as NodeJS.ErrnoException | undefined)?.code === 'ENOENT', out: (res.stdout ?? '').trim(), err: (res.stderr ?? '').trim() };
}

const indent = (text: string) => text.split(/\r?\n/).slice(-15).map((l) => `    ${l}`).join('\n');

/** Creates the repository, unless `dir` already is in one, and commits everything. */
export function setUpGit(dir: string): GitResult {
  const inside = git(dir, ['rev-parse', '--is-inside-work-tree'], { ...gitEnv(), LC_ALL: 'C' });
  if (inside.missing) return { committed: false, note: 'git is not installed, so the project has no repository.' };
  // Git refuses to read a repository another user owns; it is one all the same.
  if (inside.ok || /dubious ownership/.test(inside.err)) {
    const top = git(dir, ['rev-parse', '--show-toplevel']);
    return {
      committed: false,
      note: `The project is inside the git repository${top.ok && top.out ? ` at ${top.out}` : ' around it'}, so no new one was created. Commit the new files there.`,
    };
  }

  const init = git(dir, ['init', '--quiet']);
  if (!init.ok) return { committed: false, note: `\`git init\` failed, so the project has no repository:\n${indent(init.err)}` };

  const commitCommand = 'git add -A\n    git commit -m "Initial commit"';
  const add = git(dir, ['add', '-A']);
  const commit = add.ok ? git(dir, ['commit', '--quiet', '-m', 'Initial commit']) : add;
  if (commit.ok) return { committed: true, note: '' };

  if (add.ok && (!git(dir, ['var', 'GIT_AUTHOR_IDENT']).ok || !git(dir, ['var', 'GIT_COMMITTER_IDENT']).ok)) {
    return {
      committed: false,
      note: `The repository was created, but the first commit failed because git does not know your name and email. Set them, then commit in the project:\n    git config --global user.name "Your Name"\n    git config --global user.email "you@example.com"\n    ${commitCommand}`,
    };
  }
  const said = [commit.out, commit.err].filter(Boolean).join('\n');
  return {
    committed: false,
    note: `The repository was created, but the first commit failed${said ? `. Git or one of its hooks said:\n${indent(said)}\n  ` : '. '}Fix that, then commit in the project:\n    ${commitCommand}`,
  };
}
