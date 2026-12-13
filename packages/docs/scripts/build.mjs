#!/usr/bin/env node
/**
 * Builds @krate/docs: copies the framework docs (the same page set the compiler
 * embeds, from scripts/krate-docs-files.mjs) into docs/, and writes INDEX.md
 * and llms.txt listing every page with its title and description.
 *
 *   node scripts/build.mjs           # generate
 *   node scripts/build.mjs --check   # fail unless the generated files are present (prepack)
 *
 * docs/, INDEX.md and llms.txt are generated and gitignored. Edit the source
 * under packages/web/src/content/docs.
 */

import { copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';
import { docsSource, frameworkDocs, frontmatter, listMarkdown } from '../../../scripts/krate-docs-files.mjs';

const pkgDir = join(dirname(fileURLToPath(import.meta.url)), '..');
const siteURL = 'https://krate.js.org';

/** Group heading for a page: its top-level directory, or "Overview". */
function section(rel) {
  const i = rel.indexOf('/');
  if (i < 0) return 'Overview';
  const dir = rel.slice(0, i).replace(/-/g, ' ');
  return dir.charAt(0).toUpperCase() + dir.slice(1);
}

/** The docs site URL of a page, e.g. features/llms-txt.md -> /docs/features/llms-txt/. */
function siteURLOf(rel) {
  const slug = rel.replace(/\.mdx?$/, '').replace(/(^|\/)index$/, '');
  return `${siteURL}/docs/${slug ? `${slug}/` : ''}`;
}

/** Renders INDEX.md (relative links) and llms.txt (site URLs) from page records. */
export function renderIndexes(pages, version) {
  const groups = new Map();
  for (const p of pages) {
    if (!groups.has(p.section)) groups.set(p.section, []);
    groups.get(p.section).push(p);
  }
  const line = (href, p) => `- [${p.title}](${href})${p.description ? `: ${p.description}` : ''}`;
  let index = `# Krate docs (@krate/docs ${version})\n\n`;
  index += 'The Krate framework docs as Markdown, copied from https://krate.js.org/docs/. ';
  index += `Every page is listed below with its title and description. ${pages.length} pages.\n`;
  let llms = `# Krate docs\n\n> The Krate framework docs, version ${version}, as shipped in @krate/docs. Paths are relative to this file; the same pages are online at ${siteURL}/docs/.\n`;
  for (const [name, list] of groups) {
    index += `\n## ${name}\n\n${list.map((p) => line(`./docs/${p.rel}`, p)).join('\n')}\n`;
    llms += `\n## ${name}\n\n${list.map((p) => line(`./docs/${p.rel}`, p)).join('\n')}\n`;
  }
  return { index, llms };
}

/** Fails unless the package holds docs and both index files. */
export function checkBuilt(dir = pkgDir) {
  const docsDir = join(dir, 'docs');
  const problems = [];
  if (!existsSync(docsDir) || listMarkdown(docsDir).length === 0) problems.push('docs/ has no Markdown pages');
  for (const f of ['INDEX.md', 'llms.txt']) {
    if (!existsSync(join(dir, f))) problems.push(`${f} is missing`);
  }
  return problems;
}

function build() {
  const version = JSON.parse(readFileSync(join(pkgDir, 'package.json'), 'utf8')).version;
  const files = frameworkDocs();
  if (files.length === 0) throw new Error(`no docs found under ${docsSource}`);
  rmSync(join(pkgDir, 'docs'), { recursive: true, force: true });
  const pages = [];
  for (const rel of files) {
    const target = join(pkgDir, 'docs', rel);
    mkdirSync(dirname(target), { recursive: true });
    copyFileSync(join(docsSource, rel), target);
    const fm = frontmatter(readFileSync(target, 'utf8'));
    pages.push({ rel, section: section(rel), title: fm.title || rel, description: fm.description });
  }
  // The overview page first, then sections in path order.
  pages.sort((a, b) => Number(a.section !== 'Overview') - Number(b.section !== 'Overview'));
  const { index, llms } = renderIndexes(pages, version);
  writeFileSync(join(pkgDir, 'INDEX.md'), index);
  writeFileSync(join(pkgDir, 'llms.txt'), llms);
  console.log(`@krate/docs: ${files.length} pages -> docs/, INDEX.md, llms.txt`);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? '').href) {
  if (process.argv.includes('--check')) {
    const problems = checkBuilt();
    if (problems.length > 0) {
      console.error(`@krate/docs: refusing to pack: ${problems.join('; ')}. Run \`pnpm --filter @krate/docs build\` (pnpm sync:docs first).`);
      process.exit(1);
    }
  } else {
    build();
  }
}
