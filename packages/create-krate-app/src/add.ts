// `create-krate-app add <name>`: puts add-ons into a project that exists. It
// writes new files and adds missing entries to package.json; what would change
// a file of the project is printed instead.
import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { ADDON_NAMES, addMissing, addonFiles, envLines, loadAddon, refusedBuilds, type AddonName } from './addons.js';
import type { FileMap } from './files.js';
import { detectPackageManager, findUp, type PackageManager } from './pm.js';
import { blockerOf, missingIgnoreLines } from './target.js';

const LOCKFILES: [string, PackageManager][] = [
  ['pnpm-lock.yaml', 'pnpm'],
  ['yarn.lock', 'yarn'],
  ['bun.lock', 'bun'],
  ['bun.lockb', 'bun'],
  ['package-lock.json', 'npm'],
];

/** The package manager whose lockfile is in the project or a folder above it. */
export function projectPackageManager(dir: string): PackageManager {
  for (let at = dir; ; at = dirname(at)) {
    const found = LOCKFILES.find(([name]) => existsSync(join(at, name)));
    if (found) return found[1];
    if (dirname(at) === at) return detectPackageManager();
  }
}

export interface AddPlan {
  /** New files, and package.json when it changes. */
  files: FileMap;
  /** Whether package.json gets new dependencies. */
  install: boolean;
  /** What is left for the user, one entry per step. */
  todo: string[];
}

const read = (path: string) => (existsSync(path) ? readFileSync(path, 'utf-8').replace(/^\uFEFF/, '') : null);
const indent = (text: string) => text.trimEnd().split(/\r?\n/).map((l) => (l ? `    ${l}` : l)).join('\n');

/** Plans adding `names` to the project in `dir`. Throws when it is no Krate project. */
export function planAdd(dir: string, addonsRoot: string, names: AddonName[], packageManager: PackageManager): AddPlan {
  const manifestText = read(join(dir, 'package.json'));
  if (manifestText === null) throw new Error(`${dir} has no package.json. Run this in the folder of a Krate project.`);
  let manifest: Record<string, any>;
  try {
    manifest = JSON.parse(manifestText);
  } catch (err) {
    throw new Error(`${join(dir, 'package.json')} is not valid JSON: ${(err as Error).message}`);
  }
  const installed: Record<string, string> = { ...manifest.devDependencies, ...manifest.dependencies };
  // The packages of a project share one version, whatever this CLI's is.
  const krateVersion = installed['@krate/core'] ?? installed['@krate/runtime'];
  if (!krateVersion) throw new Error(`${join(dir, 'package.json')} does not depend on @krate/core. Run this in the folder of a Krate project.`);

  const opts = { packageManager, vars: { __KRATE_VERSION__: krateVersion }, className: '@types/react' in installed };
  const every = ADDON_NAMES.map((name) => loadAddon(addonsRoot, name, opts));
  const addons = every.filter((_, i) => names.includes(ADDON_NAMES[i]));
  const present = ADDON_NAMES.filter((name, i) => !names.includes(name) && Object.keys({ ...every[i].dependencies, ...every[i].devDependencies }).every((d) => d in installed));

  const plan: AddPlan = { files: new Map(), install: false, todo: [] };
  for (const [rel, content] of addonFiles(addonsRoot, names, present, opts)) {
    const blocker = blockerOf(dir, rel);
    if (!blocker) {
      plan.files.set(rel, content);
    } else if (blocker !== rel) {
      plan.todo.push(`${blocker} is not a folder, so ${rel} was not written. It would be:\n${indent(String(content))}`);
    } else if (read(join(dir, rel))?.replaceAll('\r\n', '\n') !== content) {
      plan.todo.push(`${rel} exists and was left alone. Take over what you need from this version:\n${indent(String(content))}`);
    }
  }
  if (!existsSync(join(dir, 'src', 'pages')) && [...plan.files.keys()].some((rel) => /^src\/(pages|api)\//.test(rel))) {
    plan.todo.push('The project has no src/pages. Move the new files of src/pages and src/api to the folders krate.config names.');
  }

  const before = JSON.stringify(manifest);
  const scripts: string[] = [];
  for (const addon of addons) {
    for (const [name, command] of Object.entries(addon.scripts)) {
      if (manifest.scripts?.[name] === undefined) manifest.scripts = { ...manifest.scripts, [name]: command };
      else if (manifest.scripts[name] !== command) scripts.push(`"${name}": "${command}"`);
    }
    for (const field of ['dependencies', 'devDependencies'] as const) {
      const missing = Object.fromEntries(Object.entries(addon[field]).filter(([name]) => !(name in installed)));
      if (Object.keys(missing).length === 0) continue;
      manifest[field] = addMissing(manifest[field] ?? {}, missing);
      plan.install = true;
    }
  }
  if (JSON.stringify(manifest) !== before) {
    const space = /^([ \t]+)"/m.exec(manifestText)?.[1] ?? '  ';
    let text = `${JSON.stringify(manifest, null, space)}${/\n$/.test(manifestText) ? '\n' : ''}`;
    if (manifestText.includes('\r\n')) text = text.replaceAll('\n', '\r\n');
    plan.files.set('package.json', text);
  }
  if (scripts.length > 0) plan.todo.push(`package.json has scripts of its own with these names. The add-on's are:\n${indent(scripts.join('\n'))}`);

  const builds = packageManager === 'pnpm' ? addons.flatMap((a) => a.refuseBuilds) : [];
  if (builds.length > 0) {
    const workspace = findUp(dir, 'pnpm-workspace.yaml');
    const unanswered = builds.filter((name) => !new RegExp(`^\\s+['"]?${name}['"]?\\s*:`, 'm').test(workspace ? (read(workspace) ?? '') : ''));
    if (!workspace) plan.files.set('pnpm-workspace.yaml', `# These work without their install script.\n${refusedBuilds(builds)}`);
    else if (unanswered.length > 0) plan.todo.push(`Add to ${workspace}, or \`pnpm install\` fails until you answer for these install scripts:\n${indent(refusedBuilds(unanswered))}`);
  }

  const env = addons.flatMap((a) => a.env);
  if (env.length > 0) {
    const lacks = (file: string) => {
      const text = read(join(dir, file)) ?? '';
      return env.filter((v) => !new RegExp(`^\\s*(export\\s+)?${v.name}\\s*=`, 'm').test(text));
    };
    if (!existsSync(join(dir, '.env.example'))) {
      plan.files.set('.env.example', `# Copy this file to .env and fill in the values. Never put a secret here.\n${envLines(env, false)}`);
    }
    const missing = lacks('.env').filter((v) => lacks('.env.local').includes(v));
    if (missing.length > 0) {
      const secret = missing.find((v) => v.secret);
      const how = secret ? `\n  A value for ${secret.name}: node -p "require('crypto').randomBytes(33).toString('base64url')"` : '';
      plan.todo.push(`Add these to .env:\n${indent(envLines(missing, false))}${how}`);
    }
    const undocumented = existsSync(join(dir, '.env.example')) ? lacks('.env.example').map((v) => v.name) : [];
    if (undocumented.length > 0) plan.todo.push(`Name ${undocumented.join(', ')} in .env.example, without the secret values.`);
  }
  const ignore = [...(env.length > 0 ? ['.env\n.env.*\n!.env.example'] : []), ...addons.map((a) => a.gitignore.join('\n')).filter(Boolean)];
  const lines = missingIgnoreLines(read(join(dir, '.gitignore')) ?? '', ignore.join('\n\n')).flat();
  if (lines.length > 0) plan.todo.push(`Add these lines to .gitignore:\n${indent(lines.join('\n'))}`);

  plan.todo.push(...addons.flatMap((a) => a.next));
  return plan;
}
