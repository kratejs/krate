#!/usr/bin/env node
/**
 * Writes the summary of a release run: what is on npm and how it was checked,
 * or what failed and what to do about it.
 *
 *   node scripts/release-summary.mjs >> "$GITHUB_STEP_SUMMARY"
 *
 * Env: GITHUB_TOKEN, GITHUB_REPOSITORY, GITHUB_RUN_ID, GITHUB_SHA, RELEASE,
 * VERSION, DIST_TAG, DRY_RUN, DATA (the directory with the <package>.json files
 * and ci-failure.json).
 */
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { failed, failureOf, github, jobsOf } from './release-github.mjs';
import { change, megabytes, platformName, previousTag, publishedSizes, readSizes, shown } from './release-notes.mjs';
import { npmPackageNames } from './release-packages.mjs';
import { viewVersion } from './publish-packages.mjs';

/** "under a minute", "26 min", "1 h 4 min". */
export function duration(seconds) {
  if (seconds < 60) return 'under a minute';
  const min = Math.round(seconds / 60);
  return min < 60 ? `${min} min` : `${Math.floor(min / 60)} h ${min % 60} min`;
}

const cell = (n) => (n ? megabytes(n) : '');

function table(sizes, before, previous) {
  const rows = shown.filter((t) => sizes[t.pkg]);
  if (rows.length === 0) return [];
  return [
    '### Packages',
    '',
    `| Platform | Build | Compiler | Native shell | Download | ${previous ? `Since ${previous}` : 'Change'} |`,
    '|---|---:|---:|---:|---:|---:|',
    ...rows.map((t) => {
      const s = sizes[t.pkg];
      return `| ${platformName(t)} | ${s.seconds ? duration(s.seconds) : ''} | ${cell(s.programs?.krate)} | ${cell(s.programs?.['krate-shell'])} | ${megabytes(s.packed)} MB | ${change(s.packed, before[t.pkg])} |`;
    }),
    '',
    'Sizes in MB.',
    '',
  ];
}

const fence = (lines) => (lines.length > 0 ? ['```', ...lines.map((l) => l.replaceAll('```', "'''")), '```', ''] : []);

/**
 * @param {{ release: string, version: string, tag: string, dry: boolean, seconds: number, total: number, onNpm: number,
 *           failures: { job: string, step: string, url: string, lines: string[] }[], why?: string, steps: { name: string, state: string }[],
 *           sizes: object, before: object, previous?: string, latest?: string }} o
 */
export function renderSummary({ release, version, tag, dry, seconds, total, onNpm, failures, why, steps, sizes, before, previous, latest }) {
  const out = [];
  const npm = `https://www.npmjs.com/package/@krate/core/v/${version}`;
  const page = `https://github.com/kratejs/krate/releases/tag/v${release}`;
  const ok = failures.length === 0 && !why;
  if (ok) {
    out.push(`# ${dry ? `Dry run of ${release}` : `Krate ${release} is on npm`}`, '');
    out.push('> [!TIP]', `> **${dry ? 'Everything passed' : 'Released'} in ${duration(seconds)}**\\`);
    if (dry) out.push('> Nothing was published, tagged or released.', '');
    else out.push(`> ${total} packages under \`${tag}\`.${tag !== 'latest' && latest ? ` \`latest\` stays on ${latest}.` : ''}`, '', `[Release page](${page}) · [@krate/core on npm](${npm})`, '');
  } else if (!dry && onNpm === total) {
    // Everything is up, and a check after it failed.
    out.push(`# Krate ${release} is on npm, but a check after it failed`, '');
    out.push('> [!WARNING]', `> **${total} packages are published**\\`, '> Look at the failure below before telling anyone about the version.', '');
  } else {
    out.push(`# ${dry ? `The dry run of ${release} failed` : `Krate ${release} was not released`}`, '');
    if (dry || onNpm === 0) out.push('> [!CAUTION]', '> **Nothing was published**\\', '> There is no package, tag or release page of this version.', '');
    else out.push('> [!CAUTION]', `> **${onNpm} of ${total} packages are on npm**\\`, '> `@krate/core` goes up last. Re-run the failed jobs: they publish the rest.', '');
  }
  if (!ok) {
    out.push('## What failed', '');
    if (why && failures.length === 0) out.push(why, '');
    for (const f of failures) out.push(`**${f.job}**${f.step ? `, at "${f.step}"` : ''}`, '', ...fence(f.lines), `[Open the log](${f.url})`, '');
    if (onNpm === 0 || dry) {
      out.push('## What to do', '');
      out.push('- A fault of the code: fix it on `rust` and start the release again. The version stays the same, and there is no tag to remove.');
      out.push('- A fault of a runner or of GitHub: re-run the failed jobs. The packages that are built are kept.', '');
    }
  }
  out.push(...table(sizes, before, previous));
  if (ok) {
    out.push('### Checked before publishing', '');
    if (!dry) out.push('- Rust CI passed on this commit, on Linux, macOS and Windows');
    out.push('- New apps install, build and run from these packages', '- A site is served on Debian and Alpine without Node', '- A desktop app builds and packages', '');
    if (!dry) out.push('### Checked on npm', '', `- All ${total} packages answer at this version and tag`, '- A site built with them is served on Debian and Alpine without Node', '- The Go module of native apps is found', '');
  }
  out.push('### Steps', '', '| | |', '|---|---|', ...steps.map((s) => `| ${s.name} | ${s.state} |`), '');
  return `${out.join('\n')}\n`;
}

/** What to say of a job. */
export function state(job) {
  if (job.status !== 'completed') return 'not finished';
  const took = duration((Date.parse(job.completed_at) - Date.parse(job.started_at)) / 1000);
  return { success: `✓ ${took}`, skipped: 'not started', cancelled: 'stopped' }[job.conclusion] ?? `✗ failed after ${took}`;
}

async function main() {
  const { GITHUB_RUN_ID: run, RELEASE: release, VERSION: version, DIST_TAG: tag, DRY_RUN, DATA = 'release-data' } = process.env;
  const call = github();
  const dry = DRY_RUN === 'true';
  const jobs = (await jobsOf(call, run)).filter((j) => j.name !== 'Summary');
  const { run_started_at: began } = await call(`/actions/runs/${run}`);
  const file = join(DATA, 'ci-failure.json');
  const ci = existsSync(file) ? JSON.parse(readFileSync(file, 'utf8')) : undefined;
  const failures = [];
  if (ci) for (const f of ci.failures) failures.push({ ...f, job: `CI, ${f.job}` });
  for (const job of jobs.filter(failed)) if (!(ci && job.name.startsWith('CI '))) failures.push(await failureOf(call, job));
  const stopped = jobs.some((j) => j.conclusion === 'cancelled');
  const names = npmPackageNames();
  const there = dry || !version ? [] : await Promise.all(names.map((n) => viewVersion(n, version)));
  const { 'ci-failure': _, ...sizes } = readSizes(DATA);
  const tags = await call('/git/matching-refs/tags/v').then((refs) => refs.map((r) => r.ref.slice('refs/tags/'.length)), () => []);
  const previous = /^\d/.test(release ?? '') ? previousTag(release, tags) : undefined;
  const latest = await fetch('https://registry.npmjs.org/-/package/@krate%2fcore/dist-tags').then((r) => r.json()).then((t) => t.latest, () => undefined);
  process.stdout.write(
    renderSummary({
      release: release || 'this version',
      version,
      tag,
      dry,
      seconds: (Date.now() - Date.parse(began)) / 1000,
      total: names.length,
      onNpm: there.filter((t) => t === true).length,
      failures,
      why: ci?.why ?? (stopped && failures.length === 0 ? 'The run was cancelled.' : undefined),
      steps: jobs.map((j) => ({ name: j.name, state: state(j) })),
      sizes,
      before: previous ? await publishedSizes(previous.slice(1)) : {},
      previous: previous?.replace(/^v(\d+\.\d+\.\d+-)?/, ''),
      latest,
    }),
  );
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  main().catch((err) => {
    console.error(`release-summary: ${err.message}`);
    process.exit(1);
  });
}
