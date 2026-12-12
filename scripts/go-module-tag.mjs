#!/usr/bin/env node
/**
 * Tags a Go module in a subdirectory of the repository on the commit of a
 * release tag, and pushes the tag. Go resolves the module
 * github.com/kratejs/krate/packages/native@v0.5.1 by the tag
 * packages/native/v0.5.1, so every release needs one next to v0.5.1.
 *
 *   node scripts/go-module-tag.mjs packages/native v0.5.1
 *   node scripts/go-module-tag.mjs packages/native v0.5.1 --expect "$GITHUB_SHA"
 *   node scripts/go-module-tag.mjs packages/native v0.5.1 --dry-run
 *
 * It is safe to re-run:
 * - The tag goes on the commit the release tag points to (an annotated release
 *   tag is peeled to its commit). --expect fails when that is not the given
 *   commit, so a release tag that moved after the workflow started is caught.
 * - A tag that already exists on that commit, on the remote or locally, is
 *   left alone and the run succeeds.
 * - A tag that exists on another commit fails the run. The script never
 *   force-pushes, moves or deletes a tag; fix it by hand (RELEASE.md, "Native
 *   module tags").
 *
 * Options: --remote <name> (default origin), --expect <sha>, --dry-run (checks
 * and prints what it would do; creates and pushes nothing).
 */

import { spawnSync } from 'node:child_process';
import { pathToFileURL } from 'node:url';

const RELEASE_TAG = /^v\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/;

/** The Go module tag for a module directory and a release tag: packages/native + v0.5.1 -> packages/native/v0.5.1. */
export function moduleTag(dir, releaseTag) {
  const clean = String(dir).replace(/^\.\/+/, '').replace(/\/+$/, '');
  if (!clean || clean.startsWith('/') || clean.split('/').includes('..')) {
    throw new Error(`"${dir}" is not a module directory relative to the repository root`);
  }
  if (!RELEASE_TAG.test(releaseTag)) throw new Error(`"${releaseTag}" is not a release tag (expected vX.Y.Z or vX.Y.Z-pre.N)`);
  return `${clean}/${releaseTag}`;
}

/**
 * Decides what to do about a module tag.
 * @param {{ tag: string, target: string, remote: string | null, local: string | null }} s
 *   target is the commit the tag must be on; remote and local are the commits
 *   the tag points to there (peeled), or null when it does not exist.
 * @returns {{ action: 'skip' | 'push' | 'create-and-push', message: string } | { error: string }}
 */
export function plan({ tag, target, remote, local }) {
  const elsewhere = (where, sha) =>
    `${tag} already exists ${where} on ${sha}, not on ${target}. Not moving it: check which commit the release is, ` +
    `then fix the tag by hand (RELEASE.md, "Native module tags").`;
  if (remote && remote !== target) return { error: elsewhere('on the remote', remote) };
  if (local && local !== target) return { error: elsewhere('locally', local) };
  if (remote) return { action: 'skip', message: `${tag} already exists on ${target}; nothing to do` };
  if (local) return { action: 'push', message: `${tag} exists locally on ${target}; pushing it` };
  return { action: 'create-and-push', message: `tagging ${target} as ${tag} and pushing it` };
}

function git(args, { cwd, allowFail = false } = {}) {
  const r = spawnSync('git', args, { cwd, encoding: 'utf8' });
  if (r.error) throw r.error;
  if (r.status !== 0 && !allowFail) {
    throw new Error(`git ${args.join(' ')} failed (exit ${r.status}): ${(r.stderr || r.stdout).trim()}`);
  }
  return { ok: r.status === 0, out: r.stdout.trim() };
}

/** The commit a local ref peels to, or null when it does not exist. */
function localCommit(ref, cwd) {
  const r = git(['rev-parse', '-q', '--verify', `${ref}^{commit}`], { cwd, allowFail: true });
  return r.ok && r.out ? r.out : null;
}

/** The commit a tag on the remote peels to, or null when the remote has no such tag. */
function remoteCommit(remote, tag, cwd) {
  const { out } = git(['ls-remote', '--tags', remote, `refs/tags/${tag}`, `refs/tags/${tag}^{}`], { cwd });
  let direct = null;
  let peeled = null;
  for (const line of out.split('\n').filter(Boolean)) {
    const [sha, ref] = line.split('\t');
    if (ref === `refs/tags/${tag}^{}`) peeled = sha;
    else if (ref === `refs/tags/${tag}`) direct = sha;
  }
  // A lightweight tag on a commit has no ^{} line; an annotated tag's ^{}
  // line is the commit.
  return peeled ?? direct;
}

/**
 * @param {{ dir: string, releaseTag: string, remote?: string, expect?: string, dryRun?: boolean, cwd?: string, log?: (s: string) => void }} o
 * @returns {{ tag: string, target: string, action: string }}
 */
export function ensureModuleTag({ dir, releaseTag, remote = 'origin', expect, dryRun = false, cwd, log = console.log }) {
  const tag = moduleTag(dir, releaseTag);
  const target = localCommit(`refs/tags/${releaseTag}`, cwd);
  if (!target) throw new Error(`release tag ${releaseTag} does not exist in this clone (fetch tags first)`);
  if (expect) {
    const want = localCommit(expect, cwd);
    if (want !== target) {
      throw new Error(`release tag ${releaseTag} is on ${target}, but this run is for ${want ?? expect}; did the tag move?`);
    }
  }
  const p = plan({ tag, target, remote: remoteCommit(remote, tag, cwd), local: localCommit(`refs/tags/${tag}`, cwd) });
  if ('error' in p) throw new Error(p.error);
  log(dryRun && p.action !== 'skip' ? `dry run: ${p.message}` : p.message);
  if (dryRun || p.action === 'skip') return { tag, target, action: dryRun ? 'dry-run' : p.action };
  if (p.action === 'create-and-push') git(['tag', tag, target], { cwd });
  // No --force: if someone pushed the tag in the meantime, the push is
  // rejected instead of overwriting it, and a re-run checks it again.
  git(['push', remote, `refs/tags/${tag}`], { cwd });
  log(`pushed ${tag}`);
  return { tag, target, action: p.action };
}

function main(argv) {
  const positional = [];
  const opts = {};
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    if (a === '--dry-run') opts.dryRun = true;
    else if (a === '--remote' || a === '--expect') {
      if (i + 1 >= argv.length) throw new Error(`${a} needs a value`);
      opts[a.slice(2)] = argv[++i];
    } else if (a.startsWith('--')) throw new Error(`unknown option ${a}`);
    else positional.push(a);
  }
  if (positional.length !== 2) {
    throw new Error('usage: node scripts/go-module-tag.mjs <module-dir> <release-tag> [--remote origin] [--expect <sha>] [--dry-run]');
  }
  ensureModuleTag({ dir: positional[0], releaseTag: positional[1], ...opts });
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  try {
    main(process.argv.slice(2));
  } catch (err) {
    console.error(`go-module-tag: ${err.message}`);
    process.exit(1);
  }
}
