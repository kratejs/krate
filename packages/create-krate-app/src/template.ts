import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from 'node:fs';
import { basename, dirname, extname, join, relative } from 'node:path';
import { escapeDisplayName } from './escape.js';

const SKIP_DIRS = new Set(['node_modules', 'dist', '.krate']);
const TEXT_EXT = new Set([
  '', '.json', '.ts', '.tsx', '.js', '.jsx', '.mjs', '.cjs', '.md', '.mdx',
  '.css', '.html', '.htm', '.svg', '.txt', '.yml', '.yaml', '.toml', '.xml',
  '.map', '.webmanifest', '.go', '.mod', '.sum',
]);

// npm renames `.gitignore` to `.npmignore` and may omit dotfiles when packing,
// so templates ship dotless filenames and we restore the leading dot on copy.
const DOTFILE_RENAMES: Record<string, string> = {
  gitignore: '.gitignore',
};

// mcpConfig is the Claude Code `.mcp.json` for a new app. krate is a local
// dependency, not on PATH, so clients start it through `npx --no`, which runs
// the local bin and never installs (an unrelated npm package is named
// "krate"). Windows clients cannot spawn npx.cmd directly, hence `cmd /c`.
// Keep the launcher in sync with mcpLauncher in
// packages/compiler/cmd/krate/mcp_install.go. Unlike `krate mcp install`, the
// scaffold also passes `--allow-tasks typecheck`: it is the user's own new
// project, so agents get the typecheck tool from the first session. The
// per-project policy (.krate/mcp.json) is gitignored, so the opt-in lives here
// in the committed client config.
const ALLOW_TASKS = ['--allow-tasks', 'typecheck'];

export function mcpConfig(platform: NodeJS.Platform): string {
  const launch =
    platform === 'win32'
      ? { command: 'cmd', args: ['/c', 'npx', '--no', 'krate', 'mcp', ...ALLOW_TASKS] }
      : { command: 'npx', args: ['--no', 'krate', 'mcp', ...ALLOW_TASKS] };
  return `${JSON.stringify({ mcpServers: { krate: launch } }, null, 2)}\n`;
}

export function templateDestRel(rel: string): string {
  const renamed = DOTFILE_RENAMES[basename(rel)];
  if (!renamed) return rel;
  const dir = dirname(rel);
  return dir === '.' ? renamed : join(dir, renamed);
}

function walkDir(dir: string): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory() && SKIP_DIRS.has(entry.name)) continue;
    const full = join(dir, entry.name);
    if (entry.isDirectory()) out.push(...walkDir(full));
    else out.push(full);
  }
  return out;
}

export function copyTemplate(
  templateDir: string,
  destDir: string,
  vars: Record<string, string>,
): void {
  if (!existsSync(templateDir)) {
    throw new Error(`Template directory not found: ${templateDir}`);
  }
  for (const src of walkDir(templateDir)) {
    const rel = relative(templateDir, src);
    const dest = join(destDir, templateDestRel(rel));
    mkdirSync(dirname(dest), { recursive: true });
    if (!TEXT_EXT.has(extname(src).toLowerCase())) {
      copyFileSync(src, dest);
      continue;
    }
    let content = readFileSync(src, 'utf-8');
    const ext = extname(src);
    for (const [key, value] of Object.entries(vars)) {
      const v = key === '__PROJECT_DISPLAY_NAME__' ? escapeDisplayName(ext, value) : value;
      content = content.split(key).join(v);
    }
    writeFileSync(dest, content);
  }
}

export type TemplateName = 'react' | 'krate';

export const TEMPLATE_NAMES: readonly TemplateName[] = ['react', 'krate'];
export const DEFAULT_TEMPLATE: TemplateName = 'react';

// Returns the template for a user-supplied value, or undefined when it is not
// one of TEMPLATE_NAMES.
export function parseTemplate(value: string): TemplateName | undefined {
  const v = value.trim().toLowerCase();
  return (TEMPLATE_NAMES as readonly string[]).includes(v) ? (v as TemplateName) : undefined;
}

// Maps an interactive answer ("", "1", "2", "react", "krate") to a template.
// An empty answer picks the default; anything unrecognised returns undefined.
export function parseTemplateAnswer(answer: string): TemplateName | undefined {
  const a = answer.trim().toLowerCase();
  if (a === '') return DEFAULT_TEMPLATE;
  if (a === '1') return 'react';
  if (a === '2') return 'krate';
  return parseTemplate(a);
}

// templateDirs lists the directories that make up a template, in copy order:
// the shared `base` files first, then the template's own files, which win on
// conflict.
export function templateDirs(templatesRoot: string, name: TemplateName): string[] {
  return [join(templatesRoot, 'base'), join(templatesRoot, name)];
}

export function copyScaffold(
  templatesRoot: string,
  name: TemplateName,
  destDir: string,
  vars: Record<string, string>,
): void {
  for (const dir of templateDirs(templatesRoot, name)) copyTemplate(dir, destDir, vars);
}
