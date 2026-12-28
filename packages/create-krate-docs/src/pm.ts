// Package managers: which one to use, and how its commands are written.

import { existsSync, readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

export type PackageManager = 'npm' | 'pnpm' | 'yarn' | 'bun';

/** The nearest `name` in `dir` or a folder above it, or null. */
export function findUp(dir: string, name: string): string | null {
  for (let at = dir; ; at = dirname(at)) {
    if (existsSync(join(at, name))) return join(at, name);
    if (dirname(at) === at) return null;
  }
}

/** Whether a folder above `dir` declares workspaces in its package.json. */
export function inWorkspace(dir: string): boolean {
  for (let at = dirname(dir); ; at = dirname(at)) {
    try {
      if (JSON.parse(readFileSync(join(at, 'package.json'), 'utf-8')).workspaces) return true;
    } catch {
      // No package.json here, or not a readable one.
    }
    if (dirname(at) === at) return false;
  }
}

/** The environment of an install: Yarn in CI would refuse to write the first lockfile. */
export function installEnv(pm: PackageManager): NodeJS.ProcessEnv {
  return pm === 'yarn' ? { YARN_ENABLE_IMMUTABLE_INSTALLS: 'false', ...process.env } : process.env;
}

/** The package manager that launched the scaffolder, npm when unknown. */
export function detectPackageManager(userAgent = process.env.npm_config_user_agent ?? ''): PackageManager {
  if (userAgent.startsWith('pnpm')) return 'pnpm';
  if (userAgent.startsWith('yarn')) return 'yarn';
  if (userAgent.startsWith('bun')) return 'bun';
  return 'npm';
}

const EXEC: Record<PackageManager, string> = { npm: 'npx', pnpm: 'pnpm exec', yarn: 'yarn', bun: 'bunx' };
const ADD_DEV: Record<PackageManager, string> = { npm: 'npm i -D', pnpm: 'pnpm add -D', yarn: 'yarn add -D', bun: 'bun add -d' };

/**
 * Rewrites the npm commands of a template's text for another package manager.
 * `npx --no krate` stays: it is what .mcp.json runs, and it works on any
 * node_modules.
 */
export function rewriteCommands(text: string, pm: PackageManager): string {
  if (pm === 'npm') return text;
  return text
    .replace(/\bnpm run (?=[a-z])/g, `${pm} run `)
    .replace(/\bnpm install\b/g, `${pm} install`)
    .replace(/\bnpm i -D\b/g, ADD_DEV[pm])
    .replace(/\bnpx (?=krate\b)/g, `${EXEC[pm]} `);
}
