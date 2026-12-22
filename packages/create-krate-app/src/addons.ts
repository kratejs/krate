// Add-ons: a folder of files plus additions to package.json, .gitignore and the
// environment files. An addons/<name> folder holds:
//   addon.json           what is added besides files, and what is left to do
//   files/               files of the project
//   files-with-<other>/  files that need the other add-on too, which win
//   files-for-<starter>/ files that replace the ones of that starter
import { randomBytes } from 'node:crypto';
import { existsSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { editJson, renderTemplates, type FileMap } from './files.js';
import { rewriteCommands, type PackageManager } from './pm.js';

export type AddonName = 'auth' | 'drizzle' | 'vitest';

export const ADDON_NAMES: readonly AddonName[] = ['auth', 'drizzle', 'vitest'];

export interface EnvVariable {
  name: string;
  comment?: string;
  value?: string;
  /** Gets a random value of this many bytes in the .env of a new project. */
  secret?: number;
}

export interface Addon {
  title: string;
  dependencies: Record<string, string>;
  devDependencies: Record<string, string>;
  scripts: Record<string, string>;
  /**
   * Packages with an install script that is not needed. pnpm fails an install
   * until each one is allowed or refused.
   */
  refuseBuilds: string[];
  gitignore: string[];
  env: EnvVariable[];
  extensions: string[];
  /** In a starter's manifest: files of add-ons it has no use for. */
  omit: string[];
  next: string[];
}

export interface AddonOptions {
  packageManager: PackageManager;
  vars: Record<string, string>;
  /** Whether the project writes className (React types) or class. */
  className: boolean;
  /** Whether the project is in a pnpm workspace, whose file holds pnpm's settings. */
  inPnpmWorkspace?: boolean;
  /** The starter of a new project, and the manifest it may have. */
  starter?: { name: string; manifest: string | null };
}

/** The add-ons in a comma-separated list, or the names that are none. */
export function parseAddons(value: string): { names: AddonName[]; unknown: string[] } {
  const given = value.split(',').map((v) => v.trim().toLowerCase()).filter((v) => v !== '' && v !== 'none');
  return {
    names: ADDON_NAMES.filter((name) => given.includes(name)),
    unknown: given.filter((v) => !(ADDON_NAMES as readonly string[]).includes(v)),
  };
}

export function loadAddon(addonsRoot: string, name: AddonName, opts: AddonOptions): Addon {
  return loadManifest(join(addonsRoot, name, 'addon.json'), opts);
}

function loadManifest(path: string, opts: AddonOptions): Addon {
  let text = readFileSync(path, 'utf-8');
  for (const [key, value] of Object.entries(opts.vars)) text = text.split(key).join(JSON.stringify(value).slice(1, -1));
  const addon: Addon = { title: '', dependencies: {}, devDependencies: {}, scripts: {}, refuseBuilds: [], gitignore: [], env: [], extensions: [], omit: [], next: [], ...JSON.parse(text) };
  addon.next = addon.next.map((step) => rewriteCommands(step, opts.packageManager));
  return addon;
}

/**
 * The files of the `selected` add-ons in a project that has the `present` ones
 * already. A pair's own files are included when one of the two is new.
 */
export function addonFiles(addonsRoot: string, selected: AddonName[], present: AddonName[], opts: AddonOptions): FileMap {
  const all = ADDON_NAMES.filter((n) => selected.includes(n) || present.includes(n));
  const dirs = selected.map((name) => join(addonsRoot, name, 'files'));
  for (const name of all) {
    for (const other of all) {
      const dir = join(addonsRoot, name, `files-with-${other}`);
      if ((selected.includes(name) || selected.includes(other)) && existsSync(dir)) dirs.push(dir);
    }
  }
  const files = renderTemplates(dirs, opts.vars, opts.packageManager);
  if (!opts.className) {
    for (const [rel, content] of files) if (rel.endsWith('.tsx')) files.set(rel, String(content).replaceAll('className=', 'class='));
  }
  return files;
}

/** The lines of an environment file. Without `fill`, secrets stay empty. */
export function envLines(env: EnvVariable[], fill: boolean): string {
  return env
    .map((v) => {
      const value = v.value ?? (v.secret && fill ? randomBytes(v.secret).toString('base64url') : '');
      return `${v.comment ? `# ${v.comment}\n` : ''}${v.name}=${value}\n`;
    })
    .join('');
}

/** The setting of pnpm-workspace.yaml that answers for install scripts. */
export function refusedBuilds(names: string[]): string {
  return `allowBuilds:\n${names.map((name) => `  ${name}: false\n`).join('')}`;
}

/** Adds what `into` lacks, in order when it was sorted. */
export function addMissing(into: Record<string, string>, add: Record<string, string>): Record<string, string> {
  const keys = Object.keys(into);
  const sorted = keys.every((k, i) => i === 0 || keys[i - 1] <= k);
  const merged = Object.entries({ ...add, ...into });
  if (sorted) return Object.fromEntries(merged.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  return { ...into, ...Object.fromEntries(merged.filter(([k]) => !(k in into))) };
}

/** Puts the starter's manifest and add-ons into the files of a new project. */
export function applyAddons(files: FileMap, addonsRoot: string, names: AddonName[], opts: AddonOptions): Addon[] {
  const { starter } = opts;
  const addons = names.map((name) => loadAddon(addonsRoot, name, opts));
  if (starter?.manifest) addons.unshift(loadManifest(starter.manifest, opts));
  if (addons.length === 0) return addons;
  for (const [rel, content] of addonFiles(addonsRoot, names, [], opts)) {
    if (files.has(rel)) throw new Error(`The add-ons ${names.join(', ')} would overwrite ${rel} of the template`);
    files.set(rel, content);
  }
  const replaced = names.map((name) => join(addonsRoot, name, `files-for-${starter?.name}`)).filter(existsSync);
  for (const [rel, content] of renderTemplates(replaced, opts.vars, opts.packageManager)) files.set(rel, content);
  for (const rel of addons.flatMap((a) => a.omit)) files.delete(rel);
  editJson(files, 'package.json', (pkg) => {
    for (const addon of addons) {
      pkg.scripts = { ...pkg.scripts, ...addon.scripts };
      for (const field of ['dependencies', 'devDependencies'] as const) {
        if (Object.keys(addon[field]).length > 0) pkg[field] = addMissing(pkg[field] ?? {}, addon[field]);
      }
    }
  });
  editJson(files, '.vscode/extensions.json', (v) => v.recommendations.push(...addons.flatMap((a) => a.extensions)));

  for (const { gitignore } of addons) {
    if (gitignore.length > 0) files.set('.gitignore', `${String(files.get('.gitignore')).trimEnd()}\n\n${gitignore.join('\n')}\n`);
  }
  const builds = addons.flatMap((a) => a.refuseBuilds);
  if (opts.packageManager === 'pnpm' && builds.length > 0) {
    // A file of its own would take the project out of the workspace around it.
    if (opts.inPnpmWorkspace) addons[0].next.unshift(`Add to the pnpm-workspace.yaml above this folder, or \`pnpm install\` fails: ${refusedBuilds(builds).trim().replace(/\n */, ' { ')} }`);
    else files.set('pnpm-workspace.yaml', `# These work without their install script.\n${refusedBuilds(builds)}`);
  }
  const env = addons.flatMap((a) => a.env);
  if (env.length > 0) {
    files.set('.env.example', `${String(files.get('.env.example') ?? '')}\n${envLines(env, false)}`);
    files.set('.env', envLines(env, true));
  }
  const listed = starter?.manifest ? addons.slice(1) : addons;
  if (listed.length === 0) return addons;
  const section = `## Add-ons\n\n${listed.map((a) => `### ${a.title}\n\n${a.next.map((step) => `- ${step}`).join('\n')}\n`).join('\n')}\n`;
  files.set('README.md', String(files.get('README.md')).replace('## Learn more', () => `${section}## Learn more`));
  return addons;
}
