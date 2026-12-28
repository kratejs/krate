#!/usr/bin/env node
/**
 * Gates a release on a green full CI run of its commit, instead of the release
 * workflow re-running the compiler, native, browser and JS suites itself.
 *
 * A full run is a CI run of this exact commit from a push, the nightly
 * schedule or a manual dispatch; pull request runs are on a merge commit, so
 * they never count. The gate:
 *   - passes as soon as a full run of the commit has succeeded;
 *   - waits while one is queued or in progress;
 *   - fails as soon as a job of the last one has failed;
 *   - runs a job again when GitHub lost its machine, up to twice: no test failed;
 *   - starts CI when the commit has no full run (or only cancelled ones), then
 *     waits for that run.
 *
 * When it fails it writes what failed to ci-failure.json, for
 * scripts/release-summary.mjs. The workflow then cancels the release: the
 * builds that still run could not be released.
 *
 * Env: GITHUB_TOKEN (actions: write), GITHUB_REPOSITORY, GITHUB_SHA,
 * GITHUB_REF_NAME, optional GITHUB_API_URL, KRATE_CI_WORKFLOW,
 * KRATE_CI_GATE_TIMEOUT_MIN (default 150), KRATE_CI_GATE_POLL_SEC (default 30).
 */
import { writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { failed, failureOf, github, jobsOf, lost, pause } from './release-github.mjs';

export const WORKFLOW = process.env.KRATE_CI_WORKFLOW || 'rust-ci.yml';
const fullEvents = new Set(['push', 'schedule', 'workflow_dispatch']);

// decide looks at the CI runs of one commit and says what the gate does next:
// { action: 'pass' | 'wait' | 'fail' | 'dispatch', runs }.
export function decide(runs, sha) {
  const full = runs.filter((r) => r.head_sha === sha && fullEvents.has(r.event));
  const passed = full.filter((r) => r.status === 'completed' && r.conclusion === 'success');
  if (passed.length) return { action: 'pass', runs: passed };
  const pending = full.filter((r) => r.status !== 'completed');
  if (pending.length) return { action: 'wait', runs: pending };
  // A cancelled run says nothing about the code; a skipped or neutral one
  // did not run the suite either.
  const bad = full.filter((r) => r.conclusion === 'failure' || r.conclusion === 'timed_out' || r.conclusion === 'startup_failure');
  if (bad.length) return { action: 'fail', runs: bad };
  return { action: 'dispatch', runs: [] };
}

async function main() {
  const { GITHUB_SHA: sha, GITHUB_REF_NAME: ref } = process.env;
  if (!sha || !ref) throw new Error('GITHUB_SHA and GITHUB_REF_NAME are required');
  const call = github();
  const timeoutMin = Number(process.env.KRATE_CI_GATE_TIMEOUT_MIN || 150);
  const pollSec = Number(process.env.KRATE_CI_GATE_POLL_SEC || 30);
  const stop = async (why, jobs = []) => {
    const failures = [];
    for (const job of jobs.slice(0, 3)) failures.push(await failureOf(call, job));
    writeFileSync('ci-failure.json', JSON.stringify({ why, count: jobs.length, failures }, null, 2));
    console.log(`::error title=CI did not pass on ${sha.slice(0, 7)}::${why}`);
    process.exitCode = 1;
  };

  const deadline = Date.now() + timeoutMin * 60_000;
  let dispatched = false;
  let again = 0;
  let last = '';
  for (;;) {
    const { action, runs } = decide((await call(`/actions/workflows/${WORKFLOW}/runs?head_sha=${sha}&per_page=100`)).workflow_runs, sha);
    const line = `${action}: ${runs.map((r) => `${r.event} run on ${r.head_branch}: ${r.status}${r.conclusion ? `/${r.conclusion}` : ''} ${r.html_url}`).join('; ') || 'no full CI run of this commit'}`;
    if (line !== last) console.log(line);
    last = line;
    if (action === 'pass') return;
    if (action !== 'dispatch') {
      // With several runs, one that can still pass is worth the wait.
      const all = await Promise.all(runs.map(async (r) => (await jobsOf(call, r.id)).filter(failed)));
      const jobs = all.map((of) => of.filter((j) => !lost(j)));
      const at = all.findIndex((of, i) => of.length > 0 && jobs[i].length === 0);
      if (at !== -1 && again < 2) {
        // Its other jobs go on; a run can be started again once it has ended.
        if (runs[at].status === 'completed') {
          again++;
          console.log(`GitHub lost the machine of ${all[at].map((j) => j.name).join(', ')}: running it again`);
          await call(`/actions/runs/${runs[at].id}/rerun-failed-jobs`, { method: 'POST' }).catch((err) => console.log(err.message));
        }
        await pause(pollSec);
        continue;
      }
      if (jobs[0].length === 0) jobs[0] = all[0];
      if (action === 'fail' || jobs.every((j) => j.length > 0)) {
        return stop(jobs[0].length > 0 ? `${jobs[0].length} CI job${jobs[0].length === 1 ? '' : 's'} failed` : `the CI run failed: ${runs[0].html_url}`, jobs[0]);
      }
    } else if (!dispatched) {
      // CI can be started on a branch, not on a commit.
      const { commit } = await call(`/branches/${ref}`);
      if (commit.sha !== sha) return stop(`CI has not run on this commit, and ${ref} has moved on: start the release again from ${ref}`);
      await call(`/actions/workflows/${WORKFLOW}/dispatches`, { method: 'POST', body: { ref } });
      dispatched = true;
      console.log(`no full CI run of ${sha} yet; started one on ${ref}`);
    }
    if (Date.now() > deadline) return stop(`no CI run of this commit ended within ${timeoutMin} minutes`);
    await pause(pollSec);
  }
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`release-ci-gate: ${err.message}`);
    process.exit(1);
  });
}
