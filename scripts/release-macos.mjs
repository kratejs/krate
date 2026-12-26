#!/usr/bin/env node
/**
 * Gets the macOS packages of a release. release-macos.yml builds each on a
 * runner of its own, in a run of its own, because GitHub cancels a job that
 * waited about 15 minutes for a Mac and a run can queue only itself again from
 * outside. This starts that run, queues it again when there was no Mac, and
 * ends when both packages are there. A Mac that is done while the other still
 * waits for a runner builds the other's package too, so one Mac is enough; the
 * rest of the run is cancelled.
 *
 * Writes run_id and artifacts (one per package, as a JSON list) to
 * GITHUB_OUTPUT. A re-run of the release takes the packages the first one built.
 *
 * Env: GITHUB_TOKEN (actions: write), GITHUB_REPOSITORY, GITHUB_SHA,
 * GITHUB_REF_NAME, GITHUB_RUN_ID, VERSION, optional GITHUB_API_URL,
 * KRATE_MACOS_TIMEOUT_MIN (default 240), KRATE_MACOS_POLL_SEC (default 20).
 */
import { appendFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { failed, failureOf, github, jobsOf, pause } from './release-github.mjs';

export const WORKFLOW = 'release-macos.yml';
export const packages = ['core-darwin-arm64', 'core-darwin-x64'];

/** The title of the macOS run of a release run (run-name in release-macos.yml). */
export const title = (release) => `macOS packages of release ${release}`;

// decide looks at the macOS run, its latest jobs and its artifacts and says
// what to do next: { action: 'start' | 'use' | 'wait' | 'requeue' | 'fail' }.
// An artifact is platform-<package>--<the Mac that built it>.
export function decide(run, jobs, artifacts) {
  if (!run) return { action: 'start' };
  const built = packages.map((pkg) => artifacts.find((a) => a.name.startsWith(`platform-${pkg}--`) && !a.expired)?.name);
  if (built.every(Boolean)) return { action: 'use', artifacts: built };
  // The other Mac may still build both.
  if (run.status !== 'completed') return { action: jobs.length > 0 && jobs.every(failed) ? 'fail' : 'wait' };
  return { action: jobs.some(failed) ? 'fail' : 'requeue' };
}

async function main() {
  const { GITHUB_SHA: sha, GITHUB_REF_NAME: ref, GITHUB_RUN_ID: release, VERSION: version } = process.env;
  if (!sha || !ref || !release || !version) throw new Error('GITHUB_SHA, GITHUB_REF_NAME, GITHUB_RUN_ID and VERSION are required');
  const call = github();
  const pollSec = Number(process.env.KRATE_MACOS_POLL_SEC || 20);
  const timeoutMin = Number(process.env.KRATE_MACOS_TIMEOUT_MIN || 240);
  const deadline = Date.now() + timeoutMin * 60_000;
  let started = false;
  // The attempt last queued again: its result was dealt with.
  let requeued = 0;
  let errors = 0;
  let last = '';
  while (Date.now() < deadline) {
    try {
      const { workflow_runs: runs } = await call(`/actions/workflows/${WORKFLOW}/runs?event=workflow_dispatch&per_page=30`);
      const run = runs.find((r) => r.display_title === title(release));
      const jobs = run ? await jobsOf(call, run.id) : [];
      const artifacts = run ? (await call(`/actions/runs/${run.id}/artifacts?per_page=100`)).artifacts : [];
      const next = decide(run, jobs, artifacts);
      const line = run ? `attempt ${run.run_attempt}: ${jobs.map((j) => `${j.name}: ${j.conclusion || j.status}`).join(', ')} ${run.html_url}` : 'no macOS run yet';
      if (line !== last) console.log(line);
      last = line;
      if (next.action === 'start' && !started) {
        await call(`/actions/workflows/${WORKFLOW}/dispatches`, { method: 'POST', body: { ref, inputs: { release, sha, version } } });
        started = true;
      } else if (next.action === 'use') {
        console.log(`using ${next.artifacts.join(' and ')}`);
        if (process.env.GITHUB_OUTPUT) appendFileSync(process.env.GITHUB_OUTPUT, `run_id=${run.id}\nartifacts=${JSON.stringify(next.artifacts)}\n`);
        return;
      } else if (next.action === 'fail') {
        const { job, step, url, lines } = await failureOf(call, jobs.find(failed));
        console.log(`${lines.join('\n')}\n::error title=The macOS packages did not build::${job}, ${step}: ${url}`);
        process.exit(1);
      } else if (next.action === 'requeue' && run.run_attempt > requeued) {
        await call(`/actions/runs/${run.id}/rerun-failed-jobs`, { method: 'POST' });
        requeued = run.run_attempt;
        console.log('no Mac was free; queued the builds again');
      }
      errors = 0;
    } catch (err) {
      // An API hiccup must not end a release that is hours in.
      if (++errors >= 5) throw err;
      console.log(`retrying: ${err.message}`);
    }
    await pause(pollSec);
  }
  console.log(`::error title=No macOS packages::They were not built within ${timeoutMin} minutes.`);
  process.exit(1);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`release-macos: ${err.message}`);
    process.exit(1);
  });
}
