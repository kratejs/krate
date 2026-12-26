#!/usr/bin/env node
/**
 * Decides what a run of the release workflow releases, before it builds
 * anything, and writes it for $GITHUB_OUTPUT:
 *
 *   release     the version at the top of CHANGELOG.md
 *   version     the same, or 0.0.0-dry.<run> for a dry run, which no package has
 *   dist_tag    alpha, beta, rc, latest, or latest-<major>.<minor>
 *   prerelease  true or false
 *
 *   node scripts/release-plan.mjs [--dry-run] >> "$GITHUB_OUTPUT"
 *
 * It fails when the changelog has no version to release, when the branch is not
 * one releases come from, and when the version has a tag.
 *
 * Env: GITHUB_REF_NAME, GITHUB_RUN_NUMBER.
 */
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { sections } from './release-notes.mjs';
import { distTag, npmLatest } from './release-tag.mjs';

export const branches = ['rust', 'main'];

/** @param {{ changelog: string, branch: string, dry: boolean, run: string, tagged?: string, latest?: () => string | undefined }} o */
export function plan({ changelog, branch, dry, run, tagged, latest = () => undefined }) {
  const [top] = sections(changelog);
  if (!top) throw new Error('CHANGELOG.md has no version');
  if (dry) return { release: top.version, version: `0.0.0-dry.${run}`, dist_tag: 'dry', prerelease: true };
  if (top.version === 'Unreleased') throw new Error('the top of CHANGELOG.md is "Unreleased": give it the version and the date of the release');
  if (!top.date) throw new Error(`the heading of ${top.version} in CHANGELOG.md has no date`);
  if (!branches.includes(branch)) throw new Error(`a release starts from ${branches.join(' or ')}, not from ${branch}; tick "Dry run" to try this branch`);
  if (tagged) throw new Error(`v${top.version} is released already, from ${tagged.slice(0, 9)}: add the next version to CHANGELOG.md`);
  const { tag, prerelease } = distTag(top.version, top.version.includes('-') ? undefined : latest());
  return { release: top.version, version: top.version, dist_tag: tag, prerelease };
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  try {
    const root = join(dirname(fileURLToPath(import.meta.url)), '..');
    const changelog = readFileSync(join(root, 'CHANGELOG.md'), 'utf8');
    const [top] = sections(changelog);
    const { GITHUB_REF_NAME: branch = '', GITHUB_RUN_NUMBER: run = '0' } = process.env;
    const lookup = spawnSync('git', ['ls-remote', '--tags', 'origin', `refs/tags/v${top?.version}`], { cwd: root, encoding: 'utf8' });
    if (lookup.status !== 0) throw new Error(`git ls-remote failed: ${lookup.stderr.trim()}`);
    const out = plan({ changelog, branch, run, dry: process.argv.includes('--dry-run'), tagged: lookup.stdout.split('\t')[0] || undefined, latest: () => npmLatest('@krate/core') });
    for (const [key, value] of Object.entries(out)) console.log(`${key}=${value}`);
    console.error(`release-plan: ${JSON.stringify(out)}`);
  } catch (err) {
    console.error(`::error title=No release::${err.message}`);
    process.exit(1);
  }
}
