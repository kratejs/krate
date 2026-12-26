#!/usr/bin/env node
/**
 * Publishes package directories to npm, skipping versions that are already
 * there so a failed release can be re-run.
 *
 *   node scripts/publish-packages.mjs <dist-tag>
 *   node scripts/publish-packages.mjs --check-registered [version]
 *   node scripts/publish-packages.mjs --wait <dist-tag>
 *
 * It publishes the platform packages in dist-platform/ and the packages of
 * release-packages.mjs, several at a time: a package goes up once the ones it
 * depends on are there, and @krate/core is alone at the end, so nobody can
 * install a compiler whose programs are missing. --wait ends once npm serves all
 * of them under the dist-tag, which takes it a few minutes.
 *
 * `pnpm publish` of a version that exists fails (E403), so a re-run after a
 * partial publish used to stop at the first package the earlier run had
 * published and never reach the rest. A skipped package is not re-checked: it
 * is whatever the earlier run uploaded.
 *
 * The release workflow publishes with npm trusted publishing (OIDC), which can
 * only publish a package that already exists. Before publishing anything,
 * every package must be on npm; a new one is published once by hand with
 * scripts/npm-trust.mjs (see RELEASE.md). --check-registered runs that check
 * alone for every package a release publishes, so the workflow fails before it
 * builds anything. With a version it also fails when a package has that one:
 * another commit may have published it, and a release is of one commit.
 */

import { spawn } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { platforms } from './platform-package.mjs';
import { npmPackageNames, releasePackages } from './release-packages.mjs';

const shell = process.platform === 'win32';

async function registry(path) {
  for (let i = 0; ; i++) {
    try {
      const res = await fetch(`https://registry.npmjs.org/${path}`, { headers: { accept: 'application/vnd.npm.install-v1+json', 'cache-control': 'no-cache' } });
      if (res.status === 404) return false;
      if (res.ok) return true;
      throw new Error(`npm answered ${res.status}`);
    } catch (err) {
      if (i >= 3) return err;
      await new Promise((r) => setTimeout(r, 2000 * (i + 1)));
    }
  }
}

/** True when name@version is on the registry, false when it is not, an Error for anything else. */
export const viewVersion = (name, version) => registry(`${name.replace('/', '%2f')}/${version}`);

/** True when the package exists on the registry, false when it does not, an Error for anything else. */
export const viewPackage = (name) => registry(name.replace('/', '%2f'));

/** The packages of names that are not on npm yet, or an Error when the registry cannot tell. */
export async function missingPackages(names, exists = viewPackage) {
  const found = await Promise.all(names.map((name) => exists(name)));
  const unknown = found.findIndex((f) => f instanceof Error);
  if (unknown !== -1) return new Error(`${names[unknown]}: cannot tell whether it is on npm: ${found[unknown].message}`);
  return names.filter((_, i) => !found[i]);
}

/** What to do about packages that are not on npm yet. */
export function newPackageMessage(missing) {
  return [
    `${missing.join(', ')} ${missing.length === 1 ? 'is' : 'are'} not on npm yet.`,
    'The release workflow publishes with npm trusted publishing, which cannot create a package.',
    'Publish a placeholder and trust the workflow once, from a machine logged in to npm (see RELEASE.md, "Trusted publishing"):',
    `  node scripts/npm-trust.mjs ${missing.join(' ')}`,
    'then re-run the release job. Nothing was published.',
  ].join('\n');
}

/** What to do about packages that have the version already. */
export function takenMessage(taken, total, version) {
  return taken.length === total
    ? `${version} is on npm already: add the next version to CHANGELOG.md`
    : `${taken.length} of ${total} packages are on npm at ${version}, from a release that did not end: re-run the failed jobs of that run, or add the next version to CHANGELOG.md`;
}

/** Runs pnpm publish and gives { ok, log }: packages go up at the same time, and their lines must not mix. */
function pnpmPublish(dir, tag) {
  return new Promise((done) => {
    const child = spawn('pnpm', ['publish', '--access', 'public', '--no-git-checks', '--tag', tag], { cwd: dir, shell });
    let log = '';
    for (const stream of [child.stdout, child.stderr]) stream.on('data', (chunk) => (log += chunk));
    child.on('error', (err) => done({ ok: false, log: err.message }));
    child.on('close', (code) => done({ ok: code === 0, log }));
  });
}

/** The packages in groups: each depends only on ones of the groups before it, and the last one is alone. */
export function waves(manifests, last = '@krate/core') {
  const names = new Set(manifests.map((m) => m.name));
  const needs = (m) => Object.keys({ ...m.dependencies, ...m.peerDependencies, ...m.optionalDependencies }).filter((n) => names.has(n) && n !== m.name && n !== last);
  const out = [];
  const done = new Set();
  let left = manifests.filter((m) => m.name !== last);
  while (left.length > 0) {
    const ready = left.filter((m) => needs(m).every((n) => done.has(n)));
    // Packages that need each other have no order.
    const wave = ready.length > 0 ? ready : left;
    out.push(wave);
    for (const m of wave) done.add(m.name);
    left = left.filter((m) => !done.has(m.name));
  }
  const end = manifests.filter((m) => m.name === last);
  return end.length > 0 ? [...out, end] : out;
}

/**
 * @param {{ dirs: string[], tag: string, read?: (dir: string) => {name: string, version: string},
 *           view?: typeof viewVersion, exists?: typeof viewPackage, publish?: typeof pnpmPublish,
 *           log?: (s: string) => void, atOnce?: number }} opts
 * @returns {Promise<{ published: string[], skipped: string[], failed?: string }>}
 */
export async function publishAll({ dirs, tag, read = readManifest, view = viewVersion, exists = viewPackage, publish = pnpmPublish, log = console.log, atOnce = 6 }) {
  const result = { published: [], skipped: [] };
  const dirOf = new Map(dirs.map((dir) => [read(dir), dir]));
  const missing = await missingPackages([...dirOf.keys()].map((m) => m.name), exists);
  if (missing instanceof Error) {
    result.failed = missing.message;
    return result;
  }
  if (missing.length > 0) {
    result.failed = newPackageMessage(missing);
    return result;
  }
  const failures = [];
  const one = async (manifest) => {
    const id = `${manifest.name}@${manifest.version}`;
    const published = await view(manifest.name, manifest.version);
    if (published instanceof Error) {
      failures.push(`${id}: cannot tell whether it is published: ${published.message}`);
    } else if (published) {
      log(`${id} is already on npm; skipping (left as the earlier run published it)`);
      result.skipped.push(id);
    } else {
      const done = await publish(dirOf.get(manifest), tag);
      if (done.ok) {
        log(`published ${id} (${tag})`);
        result.published.push(id);
      } else {
        log(done.log);
        failures.push(`${id}: pnpm publish failed`);
      }
    }
  };
  for (const wave of waves([...dirOf.keys()])) {
    const queue = [...wave];
    // What has started goes on to its end; nothing starts after a failure.
    await Promise.all(Array.from({ length: Math.min(atOnce, queue.length) }, async () => {
      for (let next; failures.length === 0 && (next = queue.shift()); ) await one(next);
    }));
    if (failures.length > 0) {
      result.failed = failures.join('\n');
      return result;
    }
  }
  return result;
}

/** Waits until npm serves every package at the version and under the tag; gives the ones it does not. */
export async function waitForNpm({ names, version, tag, get = fetch, wait = (s) => new Promise((r) => setTimeout(r, s * 1000)), tries = 40 }) {
  let left = names;
  for (let i = 0; ; i++) {
    const seen = await Promise.all(
      left.map(async (name) => {
        try {
          const res = await get(`https://registry.npmjs.org/${name.replace('/', '%2f')}`, { headers: { accept: 'application/vnd.npm.install-v1+json', 'cache-control': 'no-cache' } });
          const doc = res.ok ? await res.json() : {};
          return !!doc.versions?.[version] && doc['dist-tags']?.[tag] === version;
        } catch {
          return false;
        }
      }),
    );
    left = left.filter((_, at) => !seen[at]);
    if (left.length === 0 || i + 1 >= tries) return left;
    await wait(15);
  }
}

function readManifest(dir) {
  return JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8'));
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  if (process.argv[2] === '--check-registered') {
    const names = npmPackageNames();
    const missing = await missingPackages(names);
    if (missing instanceof Error) {
      console.error(`publish-packages: ${missing.message}`);
      process.exit(1);
    }
    if (missing.length > 0) {
      console.error(`publish-packages: ${newPackageMessage(missing)}`);
      process.exit(1);
    }
    const version = process.argv[3];
    const there = version ? await Promise.all(names.map((name) => viewVersion(name, version))) : [];
    const unknown = there.find((t) => t instanceof Error);
    const taken = names.filter((_, i) => there[i] === true);
    if (unknown || taken.length > 0) {
      console.error(`::error title=No release::${unknown ? unknown.message : takenMessage(taken, names.length, version)}`);
      process.exit(1);
    }
    console.log(`publish-packages: all ${names.length} packages are on npm${version ? `, and none at ${version}` : ''}`);
    process.exit(0);
  }
  const root = join(dirname(fileURLToPath(import.meta.url)), '..');
  if (process.argv[2] === '--wait' && process.argv[3]) {
    const { version } = readManifest(join(root, 'packages', 'core'));
    const left = await waitForNpm({ names: npmPackageNames(), version, tag: process.argv[3] });
    if (left.length > 0) {
      console.error(`publish-packages: npm does not serve ${left.join(', ')} at ${version} as ${process.argv[3]}`);
      process.exit(1);
    }
    console.log(`publish-packages: npm serves all ${npmPackageNames().length} packages at ${version} as ${process.argv[3]}`);
    process.exit(0);
  }
  const tag = process.argv[2];
  if (!tag || tag.startsWith('--')) {
    console.error('usage: node scripts/publish-packages.mjs <dist-tag>\n       node scripts/publish-packages.mjs --check-registered [version]\n       node scripts/publish-packages.mjs --wait <dist-tag>');
    process.exit(1);
  }
  const dirs = [...platforms.map((t) => join(root, 'dist-platform', t.pkg)), ...releasePackages.map((dir) => join(root, 'packages', dir))];
  const result = await publishAll({ dirs, tag });
  console.log(`publish-packages: ${result.published.length} published, ${result.skipped.length} already on npm`);
  if (result.failed) {
    console.error(`publish-packages: ${result.failed}`);
    process.exit(1);
  }
}
