// Add-ons: a folder of files plus additions to package.json, .gitignore and the
// environment files. An addons/<name> folder holds:
//   addon.json           what is added besides files, and what is left to do
//   files/               files of the project
//   files-with-<other>/  files that need the other add-on too, which win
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
  /** Gets a random value in the .env of a new project. */
  secret?: boolean;
}

export interface Addon {
  name: AddonName;
  title: string;
  dependencies: Record<string, string>;
  devDependencies: Record<string, string>;
  scripts: Record<string, string>;
  gitignore: string[];
  env: EnvVariable[];
  extensions: string[];
  next: string[];
}

export interface AddonOptions {
  packageManager: PackageManager;
  vars: Record<string, string>;
  /** Whether the project writes className (React types) or class. */
  className: boolean;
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
  let text = readFileSync(join(addonsRoot, name, 'addon.json'), 'utf-8');
  for (const [key, value] of Object.entries(opts.vars)) text = text.split(key).join(JSON.stringify(value).slice(1, -1));
  const addon: Addon = { name, dependencies: {}, devDependencies: {}, scripts: {}, gitignore: [], env: [], extensions: [], next: [], ...JSON.parse(text) };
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
      const value = v.value ?? (v.secret && fill ? randomBytes(33).toString('base64url') : '');
      return `${v.comment ? `# ${v.comment}\n` : ''}${v.name}=${value}\n`;
    })
    .join('');
}

/** Adds what `into` lacks, in order when it was sorted. */
export function addMissing(into: Record<string, string>, add: Record<string, string>): Record<string, string> {
  const keys = Object.keys(into);
  const sorted = keys.every((k, i) => i === 0 || keys[i - 1] <= k);
  const merged = Object.entries({ ...add, ...into });
  if (sorted) return Object.fromEntries(merged.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
  return { ...into, ...Object.fromEntries(merged.filter(([k]) => !(k in into))) };
}

/** Puts add-ons into the files of a new project. */
export function applyAddons(files: FileMap, addonsRoot: string, names: AddonName[], opts: AddonOptions): Addon[] {
  const addons = names.map((name) => loadAddon(addonsRoot, name, opts));
  if (addons.length === 0) return addons;
  for (const [rel, content] of addonFiles(addonsRoot, names, [], opts)) {
    if (files.has(rel)) throw new Error(`The add-ons ${names.join(', ')} would overwrite ${rel} of the template`);
    files.set(rel, content);
  }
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
  const env = addons.flatMap((a) => a.env);
  if (env.length > 0) {
    files.set('.env.example', `${String(files.get('.env.example') ?? '')}\n${envLines(env, false)}`);
    files.set('.env', envLines(env, true));
  }
  const section = `## Add-ons\n\n${addons.map((a) => `### ${a.title}\n\n${a.next.map((step) => `- ${step}`).join('\n')}\n`).join('\n')}\n`;
  files.set('README.md', String(files.get('README.md')).replace('## Learn more', () => `${section}## Learn more`));
  return addons;
}
