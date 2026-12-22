#!/usr/bin/env node
/**
 * Waits for the macOS packages of a release. release-macos.yml builds them on
 * an Intel and an Apple silicon runner at once, on the same tag; the first
 * build that finishes is the one released. When GitHub had no runner for
 * either (it cancels a job after about 15 minutes without one), both are
 * queued again. A build that ran and failed fails the release once the other
 * has finished without packages too.
 *
 * Writes run_id and artifact to GITHUB_OUTPUT.
 *
 * Env: GITHUB_TOKEN (actions: write), GITHUB_REPOSITORY, GITHUB_SHA,
 * GITHUB_REF_NAME, optional GITHUB_API_URL, KRATE_MACOS_TIMEOUT_MIN
 * (default 240), KRATE_MACOS_POLL_SEC (default 30).
 */
import { appendFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

export const WORKFLOW = 'release-macos.yml';
const PREFIX = 'platform-macos-';

// decide looks at the macOS run of the tag, its latest jobs and its artifacts
// and says what to do next: { action: 'use' | 'wait' | 'requeue' | 'fail' }.
export function decide(run, jobs, artifacts) {
  if (!run) return { action: 'wait' };
  const built = artifacts.find((a) => a.name.startsWith(PREFIX) && !a.expired);
  if (built) return { action: 'use', artifact: built.name };
  if (run.status !== 'completed') return { action: 'wait' };
  if (jobs.some((j) => j.conclusion === 'failure' || j.conclusion === 'timed_out')) return { action: 'fail' };
  return { action: 'requeue' };
}

// The run of this tag and commit; a moved tag leaves runs of older commits.
export function pickRun(runs, sha, ref) {
  return runs
    .filter((r) => r.head_sha === sha && r.head_branch === ref && r.event === 'push')
    .sort((a, b) => b.id - a.id)[0];
}

async function main() {
  const { GITHUB_TOKEN: token, GITHUB_REPOSITORY: repo, GITHUB_SHA: sha, GITHUB_REF_NAME: ref } = process.env;
  if (!token || !repo || !sha || !ref) {
    console.error('release-macos: GITHUB_TOKEN, GITHUB_REPOSITORY, GITHUB_SHA and GITHUB_REF_NAME are required');
    process.exit(2);
  }
  const base = `${process.env.GITHUB_API_URL || 'https://api.github.com'}/repos/${repo}/actions`;
  const pollMs = Number(process.env.KRATE_MACOS_POLL_SEC || 30) * 1000;
  const timeoutMin = Number(process.env.KRATE_MACOS_TIMEOUT_MIN || 240);
  const call = async (path, method = 'GET') => {
    const res = await fetch(base + path, {
      method,
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: 'application/vnd.github+json',
        'X-GitHub-Api-Version': '2022-11-28',
      },
    });
    if (!res.ok) throw new Error(`${method} ${path}: HTTP ${res.status} ${await res.text()}`);
    return method === 'GET' ? res.json() : undefined;
  };

  const deadline = Date.now() + timeoutMin * 60_000;
  // The attempt last queued again: its result was dealt with.
  let requeued = 0;
  let errors = 0;
  let last = '';
  while (Date.now() < deadline) {
    try {
      const { workflow_runs: runs } = await call(`/workflows/${WORKFLOW}/runs?head_sha=${sha}&per_page=100`);
      const run = pickRun(runs, sha, ref);
      const jobs = run ? (await call(`/runs/${run.id}/jobs?per_page=100`)).jobs : [];
      const artifacts = run ? (await call(`/runs/${run.id}/artifacts?per_page=100`)).artifacts : [];
      const next = decide(run, jobs, artifacts);
      const line = run
        ? `attempt ${run.run_attempt}: ${jobs.map((j) => `${j.name}: ${j.conclusion || j.status}`).join(', ')} ${run.html_url}`
        : `no ${WORKFLOW} run of ${ref} yet`;
      if (line !== last) console.log(line);
      last = line;
      if (next.action === 'use') {
        console.log(`using ${next.artifact}`);
        if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `run_id=${run.id}\nartifact=${next.artifact}\n`);
        return;
      }
      if (next.action === 'fail') {
        console.log(`::error title=The macOS packages did not build::${run.html_url}`);
        process.exit(1);
      }
      if (next.action === 'requeue' && run.run_attempt > requeued) {
        await call(`/runs/${run.id}/rerun-failed-jobs`, 'POST');
        requeued = run.run_attempt;
        console.log('no macOS runner was available; queued both builds again');
      }
      errors = 0;
    } catch (err) {
      // An API hiccup must not end a release that is hours in.
      if (++errors >= 5) throw err;
      console.log(`retrying: ${err.message}`);
    }
    await new Promise((r) => setTimeout(r, pollMs));
  }
  console.log(`::error title=No macOS packages::Neither macOS build finished within ${timeoutMin} minutes.`);
  process.exit(1);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`release-macos: ${err.message}`);
    process.exit(1);
  });
}
