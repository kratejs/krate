import { join } from 'node:path';
import { addYarnFiles, editJson, renderTemplates, type FileMap } from './files.js';
import type { PackageManager } from './pm.js';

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

export type TemplateName = 'react' | 'krate' | 'dashboard';

export const TEMPLATE_NAMES: readonly TemplateName[] = ['react', 'krate', 'dashboard'];
export const DEFAULT_TEMPLATE: TemplateName = 'react';

// Returns the template for a user-supplied value, or undefined when it is not
// one of TEMPLATE_NAMES.
export function parseTemplate(value: string): TemplateName | undefined {
  const v = value.trim().toLowerCase();
  return (TEMPLATE_NAMES as readonly string[]).includes(v) ? (v as TemplateName) : undefined;
}

// Maps an interactive answer ("", "1" to "3", or a name) to a template.
// An empty answer picks the default; anything unrecognised returns undefined.
export function parseTemplateAnswer(answer: string): TemplateName | undefined {
  const a = answer.trim().toLowerCase();
  if (a === '') return DEFAULT_TEMPLATE;
  return TEMPLATE_NAMES[Number(a) - 1] ?? parseTemplate(a);
}

// templateDirs lists the directories that make up a template, in copy order:
// the shared `base` files first, then the template's own files and the Tailwind
// stylesheet, which win on conflict.
export function templateDirs(templatesRoot: string, name: TemplateName, tailwind = false): string[] {
  const dirs = [join(templatesRoot, 'base'), join(templatesRoot, name)];
  return tailwind ? [...dirs, join(templatesRoot, name === 'dashboard' ? 'dashboard-tailwind' : 'tailwind')] : dirs;
}

/** What a starter adds besides files, written like an add-on's addon.json, or null. */
export function starterManifest(templatesRoot: string, name: TemplateName): string | null {
  return name === 'dashboard' ? join(templatesRoot, 'dashboard.json') : null;
}

export interface ProjectOptions {
  template: TemplateName;
  packageManager: PackageManager;
  /** Where the project goes; what is above it matters to yarn. */
  targetDir: string;
  tailwind?: boolean;
  vars: Record<string, string>;
  platform?: NodeJS.Platform;
}

/** Every file of a new project. */
export function projectFiles(templatesRoot: string, opts: ProjectOptions): FileMap {
  const files = renderTemplates(templateDirs(templatesRoot, opts.template, opts.tailwind), opts.vars, opts.packageManager);
  files.set('.mcp.json', mcpConfig(opts.platform ?? process.platform));
  if (opts.tailwind) {
    editJson(files, '.vscode/extensions.json', (v) => v.recommendations.push('bradlc.vscode-tailwindcss'));
    // The CSS checker of VS Code does not know @theme, @utility and @apply.
    editJson(files, '.vscode/settings.json', (v) => {
      v['css.lint.unknownAtRules'] = 'ignore';
    });
  }
  if (opts.packageManager === 'yarn') addYarnFiles(files, opts.targetDir);
  return files;
}
