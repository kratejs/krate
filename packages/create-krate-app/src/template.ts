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
  'mcp.json': '.mcp.json',
};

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
