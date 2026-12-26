#!/usr/bin/env node
/**
 * Says which parts of a CI workflow a change can break, so that the rest does
 * not run:
 *
 *   node scripts/ci-scope.mjs rust-ci >> "$GITHUB_OUTPUT"
 *
 * A pull request is compared with its base. A push is compared with the last
 * commit of the branch that passed the workflow, so nothing is skipped on top
 * of a commit that failed. When a pull request passed the same parts with
 * exactly the same files, a push runs none of them. Runs started by hand run
 * everything, and so does a change this script cannot look up.
 *
 * Outputs: <area>=true|false for each area of the workflow; any, whether one of
 * them is true; reused, whether a pull request's run stands for this one; mark,
 * the name of the artifact by which a push finds this run (pull requests only).
 */
import { spawnSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { github } from './release-github.mjs';

/** Files no program and no test reads. The docs site is built by Cloudflare Pages on pull requests. */
const TEXT = [
  /^[^/]+\.md$/,
  /^(LICENSE|NOTICE)$/,
  /^docs\//,
  /^packages\/[^/]+\/README\.md$/,
  /^\.github\/(assets\/|ISSUE_TEMPLATE\/|pull_request_template\.md$)/,
  /^packages\/web\/public\//,
  // A test of krate-diag compares this page with the codes of the compiler.
  /^packages\/web\/src\/content\/(?!docs\/reference\/diagnostics\.md$)/,
];

/** What only the release uses. The jobs of ci.yml test it. */
const RELEASE = [
  /^scripts\/(release-|publish-packages|npm-trust|go-module-tag|report-platform-sizes)/,
  /^scripts\/(check-|sync-benchmarks)/,
  /^\.github\/workflows\/(?!rust-ci\.yml$)/,
  /^\.github\/actions\/(platform-package|release-workspace)\//,
];

/** The window layer and the shell: nothing in the compiler's crates uses them. */
const NATIVE = [/^crates\/krate-(native-platform|shell)\/(?!tests\/gohost\/)/];

/** What the crates of the native job do not use (cargo tree -p krate-shell). */
const COMPILER = [
  /^crates\/krate-(build|bundler|cli|config|css|dev|eval|frontend|highlight|ir|jseval|markdown|native|renderer|serve|tools)\//,
  /^packages\/(?!native\/|compiler\/)/,
  /^examples\//,
  /^fuzz\//,
];

const is = (rules, file) => rules.some((r) => r.test(file));

/** The areas of each workflow, and those a file can break. */
export const WORKFLOWS = {
  ci: {
    areas: ['install'],
    of: (file) => (is(TEXT, file) ? [] : ['install']),
  },
  'rust-ci': {
    areas: ['compiler', 'native'],
    of(file) {
      if (is(TEXT, file) || is(RELEASE, file)) return [];
      if (is(NATIVE, file)) return ['native'];
      if (is(COMPILER, file)) return ['compiler'];
      return ['compiler', 'native'];
    },
  },
};

/** The areas the files can break. No list of files means all of them. */
export function areasOf(workflow, files) {
  const { areas, of } = WORKFLOWS[workflow];
  if (!files) return areas;
  const hit = new Set(files.flatMap(of));
  return areas.filter((a) => hit.has(a));
}

/** The name of the artifact that says a run tested these areas of this tree. */
export const markOf = (workflow, areas, tree) => `tested.${workflow}.${areas.join('+') || 'none'}.${tree}`;

/** Every set of areas that has all of the wanted ones. */
export function covering(all, wanted) {
  return Array.from({ length: 2 ** all.length }, (_, bits) => all.filter((_a, i) => bits & (1 << i))).filter((set) => wanted.every((a) => set.includes(a)));
}

async function filesOfPull(call, number) {
  const files = [];
  for (let page = 1; ; page++) {
    const got = await call(`/pulls/${number}/files?per_page=100&page=${page}`);
    files.push(...got);
    if (got.length < 100) return names(files);
    // GitHub lists 3000 files at most.
    if (files.length >= 3000) return undefined;
  }
}

const names = (files) => files.flatMap((f) => (f.previous_filename ? [f.filename, f.previous_filename] : [f.filename]));

/** The files changed since the last commit of the branch that passed, or undefined for "all". */
async function filesOfPush(call, workflow, branch, sha) {
  const { workflow_runs: runs } = await call(`/actions/workflows/${workflow}.yml/runs?branch=${encodeURIComponent(branch)}&event=push&status=success&per_page=1`);
  if (runs.length === 0) return undefined;
  const { status, files } = await call(`/compare/${runs[0].head_sha}...${sha}`);
  // GitHub lists 300 files at most, and compares from the common ancestor.
  if (!['ahead', 'identical'].includes(status) || files.length >= 300) return undefined;
  console.error(`compared with ${runs[0].head_sha}, which passed`);
  return names(files);
}

/** The pull request run that passed these areas with the same files. */
export async function samePassed(call, workflow, wanted, tree) {
  for (const areas of covering(WORKFLOWS[workflow].areas, wanted)) {
    const { artifacts } = await call(`/actions/artifacts?name=${encodeURIComponent(markOf(workflow, areas, tree))}&per_page=20`);
    for (const { expired, workflow_run: from } of artifacts) {
      // A fork can give an artifact any name.
      if (expired || !from || from.head_repository_id !== from.repository_id) continue;
      const run = await call(`/actions/runs/${from.id}`);
      if (run.event === 'pull_request' && run.conclusion === 'success' && run.path?.split('@')[0] === `.github/workflows/${workflow}.yml`) return run;
    }
  }
}

/** What to run: { areas, reused, mark }. */
export async function scope({ call, workflow, event, branch, sha, pull, tree }) {
  const all = WORKFLOWS[workflow].areas;
  if (event === 'pull_request') {
    const areas = areasOf(workflow, await filesOfPull(call, pull));
    return { areas, mark: markOf(workflow, areas, tree) };
  }
  if (event !== 'push') return { areas: all };
  const areas = areasOf(workflow, await filesOfPush(call, workflow, branch, sha));
  const run = await samePassed(call, workflow, areas, tree);
  return run ? { areas: [], reused: run.html_url } : { areas };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const workflow = process.argv[2];
  if (!WORKFLOWS[workflow]) {
    console.error(`usage: node scripts/ci-scope.mjs <${Object.keys(WORKFLOWS).join('|')}>`);
    process.exit(1);
  }
  const { GITHUB_EVENT_NAME: event, GITHUB_REF_NAME: branch, GITHUB_SHA: sha, GITHUB_EVENT_PATH: payload } = process.env;
  const all = WORKFLOWS[workflow].areas;
  let found;
  try {
    const tree = spawnSync('git', ['rev-parse', 'HEAD^{tree}'], { encoding: 'utf8' }).stdout.trim();
    if (!/^[0-9a-f]{40}$/.test(tree)) throw new Error('git gives no tree');
    const pull = event === 'pull_request' ? JSON.parse(readFileSync(payload, 'utf8')).pull_request.number : undefined;
    found = await scope({ call: github(), workflow, event, branch, sha, pull, tree });
  } catch (err) {
    console.error(`::warning::${err.message}, so everything runs`);
    found = { areas: all };
  }
  const { areas, reused, mark } = found;
  console.error(reused ? `nothing to run: ${reused} passed with the same files` : `to run: ${areas.join(', ') || 'none of it'}`);
  for (const area of all) console.log(`${area}=${areas.includes(area)}`);
  console.log(`any=${areas.length > 0}`);
  console.log(`reused=${Boolean(reused)}`);
  console.log(`mark=${mark ?? ''}`);
}
