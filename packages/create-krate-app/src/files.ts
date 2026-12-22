// Turns template folders into a list of files, and writes that list. Nothing
// touches the disk before every file is known.
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, extname, join } from 'node:path';
import { escapeDisplayName } from './escape.js';
import { inWorkspace, rewriteCommands, type PackageManager } from './pm.js';

/** File contents by path relative to the project, always with "/". */
export type FileMap = Map<string, string | Buffer>;

const SKIP_DIRS = new Set(['node_modules', 'dist', '.krate']);
const TEXT_EXT = new Set([
  '', '.json', '.ts', '.tsx', '.js', '.jsx', '.mjs', '.cjs', '.md', '.mdx',
  '.css', '.html', '.htm', '.svg', '.txt', '.yml', '.yaml', '.toml', '.xml',
  '.map', '.webmanifest', '.go', '.mod', '.sum', '.example',
]);

// npm renames `.gitignore` to `.npmignore` and may omit dotfiles when packing,
// so templates ship dotless names and the leading dot is restored here.
const DOT_NAMES = new Set(['gitignore', 'env.example', 'vscode']);

/** The path a template file gets in the project. */
export function templateDestRel(rel: string): string {
  const parts = rel.split(/[\\/]/);
  if (DOT_NAMES.has(parts[0])) parts[0] = `.${parts[0]}`;
  return parts.join('/');
}

function walkDir(dir: string, prefix = ''): string[] {
  const out: string[] = [];
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const rel = prefix + entry.name;
    if (!entry.isDirectory()) out.push(rel);
    else if (!SKIP_DIRS.has(entry.name)) out.push(...walkDir(join(dir, entry.name), `${rel}/`));
  }
  return out;
}

/** Reads template folders in order; a later folder wins where two have the same file. */
export function renderTemplates(dirs: string[], vars: Record<string, string>, pm: PackageManager): FileMap {
  const files: FileMap = new Map();
  for (const dir of dirs) {
    if (!existsSync(dir)) throw new Error(`Template directory not found: ${dir}`);
    for (const rel of walkDir(dir)) {
      const ext = extname(rel).toLowerCase();
      const raw = readFileSync(join(dir, rel));
      if (!TEXT_EXT.has(ext)) {
        files.set(templateDestRel(rel), raw);
        continue;
      }
      let content = raw.toString('utf-8');
      if (ext === '.md') content = rewriteCommands(content, pm);
      for (const [key, value] of Object.entries(vars)) {
        const v = key === '__PROJECT_DISPLAY_NAME__' ? escapeDisplayName(ext, value) : value;
        content = content.split(key).join(v);
      }
      files.set(templateDestRel(rel), content);
    }
  }
  return files;
}

/** Changes a JSON file of the plan. */
export function editJson(files: FileMap, rel: string, edit: (value: any) => void): void {
  const value = JSON.parse(String(files.get(rel) ?? '{}'));
  edit(value);
  files.set(rel, `${JSON.stringify(value, null, 2)}\n`);
}

/** What only yarn needs. Yarn 1 does not read .yarnrc.yml. */
export function addYarnFiles(files: FileMap, targetDir: string): void {
  // Yarn 2 and later take any package.json above the project for its root and
  // refuse the install. An empty lockfile says this is a project of its own.
  if (!inWorkspace(targetDir)) files.set('yarn.lock', '');
  // Krate reads packages from node_modules, which Yarn 2 and later do not
  // create by default.
  files.set('.yarnrc.yml', 'nodeLinker: node-modules\n');
  files.set('.gitignore', `${String(files.get('.gitignore') ?? '')}\n# Yarn\n.yarn/install-state.gz\n`);
}

export function writeFiles(targetDir: string, files: FileMap): void {
  mkdirSync(targetDir, { recursive: true });
  for (const [rel, content] of files) {
    const dest = join(targetDir, rel);
    mkdirSync(dirname(dest), { recursive: true });
    writeFileSync(dest, content);
  }
}
