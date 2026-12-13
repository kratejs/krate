/**
 * The framework docs file set shared by sync-krate-docs.mjs (embedded into the
 * compiler) and packages/docs (the @krate/docs npm package), so the two always
 * hold the same pages.
 */

import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { dirname, join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

export const root = join(dirname(fileURLToPath(import.meta.url)), '..');
export const docsSource = join(root, 'packages', 'web', 'src', 'content', 'docs');

// i18n locales and old doc versions live in top-level subdirectories of the
// docs content dir. The framework docs are the DEFAULT locale at the CURRENT
// version, so those directories are not part of the set.
export function readExcludedDirs() {
  const ex = new Set();
  const cfgPath = join(root, 'packages', 'web', 'krate.config.ts');
  if (!existsSync(cfgPath)) return ex;
  const txt = readFileSync(cfgPath, 'utf8');
  const arr = (key) =>
    [...txt.matchAll(new RegExp(`${key}\\s*:\\s*\\[([^\\]]*)\\]`, 'g'))].flatMap((m) =>
      m[1]
        .split(',')
        .map((s) => s.trim().replace(/['"]/g, ''))
        .filter(Boolean),
    );
  const str = (key) => (txt.match(new RegExp(`${key}\\s*:\\s*['"]([^'"]+)['"]`)) || [])[1];
  const defaultLocale = str('defaultLocale');
  for (const l of arr('locales')) if (l !== defaultLocale) ex.add(l);
  const currentVersion = str('current');
  for (const v of arr('versions')) if (v !== currentVersion) ex.add(v);
  return ex;
}

/** Recursively list markdown files relative to `dir` (slash-separated), sorted. */
export function listMarkdown(dir, excluded = new Set(), base = dir) {
  const out = [];
  for (const name of readdirSync(dir)) {
    if (dir === base && excluded.has(name)) continue;
    const full = join(dir, name);
    if (statSync(full).isDirectory()) {
      out.push(...listMarkdown(full, excluded, base));
    } else if (name.endsWith('.md') || name.endsWith('.mdx')) {
      out.push(relative(base, full).split('\\').join('/'));
    }
  }
  return out.sort();
}

/** The framework docs pages (relative paths) in the docs site source. */
export function frameworkDocs() {
  return listMarkdown(docsSource, readExcludedDirs());
}

/** The `title` and `description` of a page's frontmatter ('' when absent). */
export function frontmatter(text) {
  const m = text.replace(/^\uFEFF/, '').match(/^---\r?\n([\s\S]*?)\r?\n---/);
  const get = (key) => {
    const line = m?.[1].match(new RegExp(`^${key}:\\s*(.*)$`, 'm'));
    return line ? line[1].trim().replace(/^(['"])(.*)\1$/, '$2') : '';
  };
  return { title: get('title'), description: get('description') };
}
