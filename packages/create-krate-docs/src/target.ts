// Decides what may be written into a folder that already holds something. The
// whole plan is made first, so a refused run leaves the folder as it was.
import { lstatSync, readdirSync, readFileSync, statSync } from 'node:fs';
import { join } from 'node:path';
import type { FileMap } from './files.js';

// What a new repository, a code host or an editor leaves in a folder.
const HARMLESS: { label: string; test: RegExp }[] = [
  { label: '.git', test: /^\.git$/ },
  { label: 'README*', test: /^readme/i },
  { label: 'LICENSE*', test: /^licen[cs]e/i },
  { label: '.gitignore', test: /^\.gitignore$/ },
  { label: '.gitattributes', test: /^\.gitattributes$/ },
  { label: '.github', test: /^\.github$/ },
  { label: '.vscode', test: /^\.vscode$/ },
  { label: '.idea', test: /^\.idea$/ },
  { label: '.DS_Store', test: /^\.DS_Store$/ },
];

export interface TargetPlan {
  /** The files to write. */
  files: FileMap;
  /** Existing files that stay as they are although the template has one. */
  kept: string[];
  /** Existing files that get the template's lines added. */
  merged: string[];
  /** Why nothing can be written, or null. */
  problem: string | null;
}

function lstat(path: string) {
  try {
    return lstatSync(path);
  } catch {
    return null;
  }
}

/** The existing path that stops `rel` from being created, or null. */
export function blockerOf(targetDir: string, rel: string): string | null {
  const parts = rel.split('/');
  for (let i = 1; i <= parts.length; i++) {
    const path = parts.slice(0, i).join('/');
    const full = join(targetDir, path);
    const link = lstat(full);
    if (!link) return null;
    if (i === parts.length) return path;
    // A folder reached through a link is still a folder.
    if (!link.isDirectory() && !statSync(full, { throwIfNoEntry: false })?.isDirectory()) return path;
  }
  return null;
}

const list = (names: string[]) => (names.length > 5 ? `${names.slice(0, 5).join(', ')} and ${names.length - 5} more` : names.join(', '));

/** Decides what happens to each file in a folder that may hold something already. */
export function planTarget(targetDir: string, files: FileMap): TargetPlan {
  const plan: TargetPlan = { files: new Map(files), kept: [], merged: [], problem: null };
  const entries = lstat(targetDir) ? readdirSync(targetDir) : [];
  const foreign = entries.filter((name) => !HARMLESS.some((h) => h.test.test(name)));
  if (foreign.length > 0) {
    plan.problem = `Directory ${targetDir} is not empty: it holds ${list(foreign)}. Choose a different name or move those files away. Only ${HARMLESS.map((h) => h.label).join(', ')} may be there already.`;
    return plan;
  }
  const readme = entries.find((name) => /^readme/i.test(name));
  if (readme && plan.files.delete('README.md')) plan.kept.push(readme);

  const conflicts = new Set<string>();
  for (const [rel, content] of plan.files) {
    const blocker = blockerOf(targetDir, rel);
    if (!blocker) continue;
    const full = join(targetDir, rel);
    if (blocker === rel && lstat(full)?.isFile()) {
      const existing = readFileSync(full);
      if (rel === '.gitignore') {
        const merged = mergeGitignore(existing.toString('utf-8'), String(content));
        if (merged === existing.toString('utf-8')) {
          plan.files.delete(rel);
        } else {
          plan.files.set(rel, merged);
          plan.merged.push(rel);
        }
        continue;
      }
      if (existing.equals(Buffer.from(content as string))) {
        plan.files.delete(rel);
        continue;
      }
    }
    conflicts.add(blocker);
  }
  if (conflicts.size > 0) {
    plan.problem = `${targetDir} already has ${list([...conflicts])}, which the template would overwrite. Move or delete it, then run this again.`;
  }
  return plan;
}

// "/dist", "dist/" and "dist" ignore the same folder at the top of a project.
function ignoreKey(pattern: string): string {
  const negated = pattern.startsWith('!');
  const body = (negated ? pattern.slice(1) : pattern).replace(/^\//, '').replace(/\/$/, '');
  return (negated ? '!' : '') + body;
}

/** The lines of `template` that `existing` lacks, by block, with each block's comments. */
export function missingIgnoreLines(existing: string, template: string): string[][] {
  const have = new Set(existing.split(/\r?\n/).map((l) => ignoreKey(l.trim())));
  // Git cannot include a file again when its folder is ignored, so a pattern
  // below an ignored folder changes nothing.
  const useless = (pattern: string): boolean => {
    const parts = ignoreKey(pattern).replace(/^!/, '').split('/');
    return parts.some((_, i) => i > 0 && have.has(parts.slice(0, i).join('/')));
  };
  const missing = (pattern: string) => !have.has(ignoreKey(pattern));
  const out: string[][] = [];
  for (const block of template.replace(/\r\n/g, '\n').split(/\n\s*\n/)) {
    const lines = block.split('\n').map((l) => l.trim()).filter(Boolean);
    const patterns = lines.filter((l) => !l.startsWith('#') && !useless(l));
    const first = patterns.findIndex(missing);
    if (first === -1) continue;
    // The last match decides, so a "!" pattern has to follow the ones it
    // makes an exception to.
    const add = patterns.some((p) => p.startsWith('!')) ? patterns.slice(first) : patterns.filter(missing);
    out.push([...lines.filter((l) => l.startsWith('#')), ...add]);
  }
  return out;
}

/** `existing` with the template's missing lines at the end, in its own line endings. */
export function mergeGitignore(existing: string, template: string): string {
  const blocks = missingIgnoreLines(existing, template);
  if (blocks.length === 0) return existing;
  const eol = existing.includes('\r\n') ? '\r\n' : '\n';
  const head = existing.trimEnd();
  const added = blocks.map((b) => b.join(eol)).join(eol + eol);
  return `${head ? head + eol + eol : ''}${added}${eol}`;
}
