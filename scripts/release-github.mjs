/**
 * What the release scripts ask of GitHub: a small API client, and what went
 * wrong in a failed job (the step and the last lines before the error).
 *
 * Env: GITHUB_TOKEN, GITHUB_REPOSITORY, optional GITHUB_API_URL.
 */

export function github(env = process.env) {
  const { GITHUB_TOKEN: token, GITHUB_REPOSITORY: repo } = env;
  if (!token || !repo) throw new Error('GITHUB_TOKEN and GITHUB_REPOSITORY are required');
  const base = `${env.GITHUB_API_URL || 'https://api.github.com'}/repos/${repo}`;
  return async (path, { method = 'GET', body, text = false } = {}) => {
    const res = await fetch(base + path, {
      method,
      headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.github+json', 'X-GitHub-Api-Version': '2022-11-28' },
      body: body && JSON.stringify(body),
    });
    if (!res.ok) throw new Error(`${method} ${path}: HTTP ${res.status} ${(await res.text()).slice(0, 500)}`);
    if (text) return res.text();
    return method === 'GET' ? res.json() : undefined;
  };
}

/** The jobs of a run's last attempt. */
export async function jobsOf(call, runId) {
  const jobs = [];
  for (let page = 1; ; page++) {
    const got = (await call(`/actions/runs/${runId}/jobs?per_page=100&page=${page}`)).jobs;
    jobs.push(...got);
    if (got.length < 100) return jobs;
  }
}

const bad = new Set(['failure', 'timed_out', 'startup_failure']);
export const failed = (job) => bad.has(job.conclusion);

/** Whether GitHub lost the machine of a failed job: then none of its steps failed. */
export const lost = (job) => failed(job) && (job.steps ?? []).length > 0 && !job.steps.some((s) => bad.has(s.conclusion)) && job.steps.some((s) => !s.conclusion);

// eslint-disable-next-line no-control-regex
const COLOR = /\u001B\[[0-9;]*m/g;

/** The lines of a job's log that say what failed: the ones before its first error. */
export function errorLines(log, most = 14) {
  const lines = log.split('\n').map((l) => l.replace(/^\S+Z /, '').replace(COLOR, '').trimEnd());
  const at = lines.findIndex((l) => l.startsWith('##[error]'));
  if (at === -1) return [];
  const own = lines[at].slice('##[error]'.length);
  const before = [];
  for (let i = at - 1; i >= 0 && before.length < most; i--) {
    if (lines[i].startsWith('##[')) break;
    if (lines[i].trim()) before.unshift(lines[i].slice(0, 200));
  }
  // "Process completed with exit code 1" says nothing the lines before do not.
  return /^Process completed with exit code/.test(own) && before.length > 0 ? before : [...before, own];
}

/** { job, step, url, lines } of a failed job. */
export async function failureOf(call, job) {
  const step = (job.steps ?? []).find((s) => bad.has(s.conclusion));
  let lines = [];
  try {
    lines = errorLines(await call(`/actions/jobs/${job.id}/logs`, { text: true }));
  } catch {
    // The log is there a moment after the job, and the summary goes without it.
  }
  return { job: job.name, step: step?.name ?? '', url: job.html_url + (step ? `#step:${step.number}:1` : ''), lines };
}

export const pause = (seconds) => new Promise((done) => setTimeout(done, seconds * 1000));
