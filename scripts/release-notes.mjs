#!/usr/bin/env node
/**
 * Writes the text of a GitHub release: the version's part of CHANGELOG.md, how
 * to install it, the size of each platform's download, and the packages and
 * commits, folded away.
 *
 *   node scripts/release-notes.mjs --release 0.7.0 --version 0.7.0 --tag latest --data release-data > notes.md
 *
 * --data is a directory with the <package>.json files of
 * scripts/report-platform-sizes.mjs. The sizes of the release before come from
 * npm; without them the page has no change column.
 */
import { spawnSync } from 'node:child_process';
import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { platforms } from './platform-package.mjs';
import { npmPackageNames } from './release-packages.mjs';
import { compareVersions } from './release-tag.mjs';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const repository = 'https://github.com/kratejs/krate';

/** The versions of a changelog, newest first: { version, date, body }. */
export function sections(changelog) {
  const parts = changelog.split(/^## /m).slice(1);
  return parts.map((part) => {
    const [heading, ...body] = part.split('\n');
    const [, version, date] = /^\[?([^\s\]]+)\]?(?:\s+\((\d{4}-\d{2}-\d{2})\))?/.exec(heading.trim()) ?? [];
    return { version, date, body: body.join('\n').trim() };
  });
}

/**
 * Markdown with each paragraph and list item on one line: a release page shows
 * the line breaks of its text, and the changelog is wrapped.
 */
export function unwrapped(markdown) {
  const out = [];
  let fence = false;
  let open = false;
  for (const line of markdown.split('\n')) {
    if (/^\s*(```|~~~)/.test(line)) {
      fence = !fence;
      open = false;
      out.push(line);
    } else if (fence || !line.trim() || /^\s*(#|\||>|<)/.test(line)) {
      open = false;
      out.push(line);
    } else if (open && !/^\s*([-*+]|\d+\.)\s/.test(line)) {
      out[out.length - 1] += ` ${line.trim()}`;
    } else {
      open = true;
      out.push(line);
    }
  }
  return out.join('\n');
}

/** The tag of the release before: a stable version is compared with the last stable one. */
export function previousTag(version, tags) {
  const stable = !version.includes('-');
  const before = tags
    .filter((t) => /^v\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$/.test(t))
    .map((t) => t.slice(1))
    .filter((v) => (!stable || !v.includes('-')) && compareVersions(v, version) < 0)
    .sort(compareVersions);
  return before.length > 0 ? `v${before.at(-1)}` : undefined;
}

const names = { win32: 'Windows', linux: 'Linux', darwin: 'macOS' };

/** What a platform is called: "Linux x64 (Alpine)". */
export function platformName(target) {
  const cpu = target.os === 'darwin' ? { arm64: 'Apple silicon', x64: 'Intel' }[target.cpu] : { arm64: 'ARM64', x64: 'x64' }[target.cpu];
  return `${names[target.os]} ${cpu}${target.musl ? ' (Alpine)' : ''}`;
}

const order = ['core-darwin-arm64', 'core-darwin-x64', 'core-win32-x64', 'core-win32-arm64', 'core-linux-x64', 'core-linux-x64-musl', 'core-linux-arm64'];
export const shown = order.map((pkg) => platforms.find((t) => t.pkg === pkg));

export const megabytes = (bytes) => (bytes / 1e6).toFixed(1);

/** "+0.3", "-1.2" or "same", in MB. */
export function change(now, before) {
  if (!now || !before) return '';
  const by = Number(megabytes(now - before));
  if (by === 0) return 'same';
  return `${by > 0 ? '+' : '-'}${Math.abs(by).toFixed(1)}`;
}

const short = (version) => version.replace(/^\d+\.\d+\.\d+-/, '');

/**
 * @param {{ release: string, version: string, tag: string, body: string, previous?: string, packages: string[],
 *           sizes: Record<string, { packed: number }>, before: Record<string, number>, commits: { sha: string, subject: string }[] }} o
 */
export function renderNotes({ release, version, tag, body, previous, packages, sizes, before, commits }) {
  const install = tag === 'latest' ? '@krate/core' : `@krate/core@${tag}`;
  const [intro, ...rest] = unwrapped(body).split(/^(?=### )/m);
  const out = [];
  if (intro.trim()) out.push(intro.trim());
  out.push(`\`\`\`sh\nnpm install ${install}\n\`\`\``);
  if (rest.length > 0) out.push(rest.join('').trim());
  const rows = shown.filter((t) => sizes[t.pkg]);
  if (rows.length > 0) {
    const compared = previous && rows.some((t) => before[t.pkg]);
    out.push(
      [
        '### Platforms',
        '',
        `| Platform | Download |${compared ? ` Since ${short(previous.slice(1))} |` : ''}`,
        `|---|---:|${compared ? '---:|' : ''}`,
        ...rows.map((t) => `| ${platformName(t)} | ${megabytes(sizes[t.pkg].packed)} MB |${compared ? ` ${change(sizes[t.pkg].packed, before[t.pkg])} |` : ''}`),
      ].join('\n'),
    );
  }
  const folded = (title, lines) => `<details>\n<summary>${title}</summary>\n\n${lines.join('\n')}\n\n</details>`;
  out.push(folded(`All ${packages.length} npm packages`, packages.map((name) => `- [\`${name}\`](https://www.npmjs.com/package/${name}/v/${version})`)));
  if (commits.length > 0) {
    out.push(folded(`${commits.length} commit${commits.length === 1 ? '' : 's'}`, commits.map((c) => `- ${c.subject} ([${c.sha.slice(0, 7)}](${repository}/commit/${c.sha}))`)));
  }
  const links = [`[Upgrading](https://krate.js.org/docs/guides/upgrading/)`];
  if (previous) links.unshift(`[Full diff](${repository}/compare/${previous}...v${release})`);
  out.push(links.join(' · '));
  return `${out.join('\n\n')}\n`;
}

/** The download size of each platform package of a version on npm, by package. */
export async function publishedSizes(version, get = fetch) {
  const out = {};
  await Promise.all(
    platforms.map(async ({ pkg }) => {
      try {
        // The first byte: the answer to a HEAD has no length.
        const res = await get(`https://registry.npmjs.org/@krate/${pkg}/-/${pkg}-${version}.tgz`, { headers: { Range: 'bytes=0-0' } });
        const size = Number(res.headers.get('content-range')?.split('/')[1]);
        await res.body?.cancel();
        if (res.ok && size > 0) out[pkg] = size;
      } catch {
        // The page goes without the comparison.
      }
    }),
  );
  return out;
}

/** The <package>.json files of a directory. */
export function readSizes(dir) {
  if (!dir || !existsSync(dir)) return {};
  return Object.fromEntries(readdirSync(dir).filter((f) => f.endsWith('.json')).map((f) => [f.slice(0, -'.json'.length), JSON.parse(readFileSync(join(dir, f), 'utf8'))]));
}

/** What people install first, the programs it brings last. */
export function listed(names) {
  const program = (name) => /^@krate\/core-/.test(name);
  return ['@krate/core', ...names.filter((n) => n !== '@krate/core' && !program(n)), ...names.filter(program)];
}

function git(...args) {
  const res = spawnSync('git', args, { cwd: root, encoding: 'utf8', maxBuffer: 1 << 26 });
  if (res.status !== 0) throw new Error(`git ${args[0]}: ${res.stderr.trim()}`);
  return res.stdout.trim().split('\n').filter(Boolean);
}

async function main(argv) {
  const opts = {};
  for (let i = 0; i < argv.length; i += 2) opts[argv[i].slice(2)] = argv[i + 1];
  const changelog = sections(readFileSync(join(root, 'CHANGELOG.md'), 'utf8'));
  const own = changelog.find((s) => s.version === opts.release);
  if (!own) throw new Error(`CHANGELOG.md has no ${opts.release}`);
  // A dry run may be of a version that has no number yet.
  const known = /^\d/.test(opts.release) ? opts.release : `${/^\d+\.\d+\.\d+/.exec(changelog[1].version)[0]}-zz`;
  const previous = previousTag(known, git('tag', '-l', 'v*'));
  const commits = previous
    ? git('log', '--no-merges', '--format=%H%x09%s', `${previous}..HEAD`)
        .map((l) => ({ sha: l.slice(0, 40), subject: l.slice(41) }))
        .filter((c) => !/^docs: the changelog of /.test(c.subject))
    : [];
  const sizes = readSizes(opts.data);
  // What npm serves is what people download; until it does, what was packed.
  for (const [pkg, packed] of Object.entries(await publishedSizes(opts.version))) sizes[pkg] = { ...sizes[pkg], packed };
  const before = previous ? await publishedSizes(previous.slice(1)) : {};
  process.stdout.write(renderNotes({ release: opts.release, version: opts.version, tag: opts.tag, body: own.body, previous, packages: listed(npmPackageNames()), sizes, before, commits }));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  main(process.argv.slice(2)).catch((err) => {
    console.error(`release-notes: ${err.message}`);
    process.exit(1);
  });
}
