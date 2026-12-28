import { spawnSync } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { planAdd, projectPackageManager } from '../src/add.js';
import { ADDON_NAMES, addMissing, addonFiles, applyAddons, loadAddon, parseAddons, type AddonName } from '../src/addons.js';
import { writeFiles, type FileMap } from '../src/files.js';
import { projectFiles, starterManifest, type TemplateName } from '../src/template.js';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const addonsRoot = join(root, 'addons');
const cli = join(root, 'dist', 'index.js');
const vars = { __PROJECT_NAME__: 'demo', __PROJECT_DISPLAY_NAME__: 'Demo', __KRATE_VERSION__: '0.9.0-alpha.1' };

/** Every subset of the add-ons. */
const combinations = ADDON_NAMES.reduce<AddonName[][]>((all, name) => [...all, ...all.map((c) => [...c, name])], [[]]);

function project(template: TemplateName, names: AddonName[], tailwind = false): FileMap {
  const files = projectFiles(join(root, 'templates'), { template, packageManager: 'npm', targetDir: tmpdir(), tailwind, vars });
  const starter = { name: template, manifest: starterManifest(join(root, 'templates'), template) };
  applyAddons(files, addonsRoot, names, { packageManager: 'npm', vars, className: template !== 'krate', starter });
  return files;
}
const json = (files: FileMap, rel: string) => JSON.parse(String(files.get(rel)));

describe('--with', () => {
  it('covers every folder of addons/', () => {
    expect(readdirSync(addonsRoot).sort()).toEqual([...ADDON_NAMES].sort());
    expect(combinations).toHaveLength(2 ** ADDON_NAMES.length);
  });

  describe.each(['react', 'krate', 'dashboard'] as const)('%s', (template) => {
    // The dashboard has its own sign-in, so the CLI drops that add-on.
    const possible = combinations.filter((c) => template !== 'dashboard' || !c.includes('auth'));
    it.each(possible.map((c) => [c.join('+') || 'none', c] as const))('%s', (_label, names) => {
      for (const tailwind of [false, true]) {
        const plain = project(template, [], tailwind);
        const files = project(template, names, tailwind);
        const pkg = json(files, 'package.json');
        const deps = { ...pkg.dependencies, ...pkg.devDependencies };
        const before = json(plain, 'package.json');
        expect(pkg.scripts).toMatchObject(before.scripts);
        expect(pkg.dependencies).toMatchObject(before.dependencies);

        const example = String(files.get('.env.example'));
        const env = String(files.get('.env') ?? '');
        for (const name of names) {
          const addon = loadAddon(addonsRoot, name, { packageManager: 'npm', vars, className: true });
          expect(deps).toMatchObject({ ...addon.dependencies, ...addon.devDependencies });
          expect(pkg.scripts).toMatchObject(addon.scripts);
          for (const { name: variable, secret } of addon.env) {
            expect(example.match(new RegExp(`^${variable}=`, 'gm'))).toHaveLength(1);
            expect(env.match(new RegExp(`^${variable}=`, 'gm'))).toHaveLength(1);
            if (secret) {
              expect(example).toMatch(new RegExp(`^${variable}=$`, 'm'));
              expect(env).toMatch(new RegExp(`^${variable}=[\\w-]{${Math.floor((secret * 4) / 3)}}$`, 'm'));
            }
          }
          expect(String(files.get('README.md'))).toContain(`### ${addon.title}`);
        }
        // Whatever an add-on's code imports is installed or answered by Krate, and nothing is left unfilled.
        for (const [rel, content] of files) {
          if (Buffer.isBuffer(content)) continue;
          expect(content, rel).not.toMatch(/__[A-Z_]+__/);
          if (!/\.tsx?$/.test(rel)) continue;
          for (const [, spec] of content.matchAll(/(?:from|import) ["']([^."'][^"']*)["']/g)) {
            const name = spec.split('/').slice(0, spec.startsWith('@') ? 2 : 1).join('/');
            if (!name.startsWith('node:') && !spec.startsWith('@/') && !['react', 'server-only'].includes(name)) expect(deps, `${rel} imports ${spec}`).toHaveProperty([name]);
          }
          if (rel.endsWith('.tsx')) expect(content, rel).not.toMatch(template === 'react' ? /\sclass=/ : template === 'krate' ? /className=/ : /<[a-z]+ class=/);
        }
      }
    });
  });

  it('no two add-ons write the same file', () => {
    const owners = new Map<string, string>();
    for (const name of ADDON_NAMES) {
      for (const rel of addonFiles(addonsRoot, [name], [], { packageManager: 'npm', vars, className: true }).keys()) {
        expect(owners.get(rel), rel).toBeUndefined();
        owners.set(rel, name);
      }
    }
  });

  it('auth runs in production mode on this machine, which needs AUTH_URL', () => {
    expect(String(project('react', ['auth']).get('.env'))).toMatch(/^AUTH_URL=http:\/\/localhost:3000$/m);
  });

  it('auth keeps its data in the database when there is one', () => {
    expect(String(project('react', ['auth']).get('src/auth.ts'))).not.toContain('adapter:');
    const both = project('react', ['auth', 'drizzle']);
    expect(String(both.get('src/auth.ts'))).toContain('adapter: DrizzleAdapter(db, schema)');
    expect(both.has('src/db/schema/auth.ts')).toBe(true);
  });

  it('answers for install scripts, which pnpm asks about, without splitting a workspace', () => {
    const files = (packageManager: 'npm' | 'pnpm', inPnpmWorkspace = false) => {
      const out = projectFiles(join(root, 'templates'), { template: 'react', packageManager, targetDir: tmpdir(), vars });
      const addons = applyAddons(out, addonsRoot, ['drizzle'], { packageManager, vars, className: true, inPnpmWorkspace });
      return { file: out.get('pnpm-workspace.yaml'), next: addons[0].next.join('\n') };
    };
    expect(files('pnpm').file).toContain('allowBuilds:\n  esbuild: false\n');
    expect(files('npm').file).toBeUndefined();
    const inside = files('pnpm', true);
    expect(inside.file).toBeUndefined();
    expect(inside.next).toContain('allowBuilds: { esbuild: false }');
  });

  it('reads a list in any order', () => {
    expect(parseAddons(' Vitest, auth,,auth')).toEqual({ names: ['auth', 'vitest'], unknown: [] });
    expect(parseAddons('none')).toEqual({ names: [], unknown: [] });
    expect(parseAddons('auth,foo').unknown).toEqual(['foo']);
  });
});

describe('add', () => {
  let dir: string;
  const put = (rel: string, text: string) => {
    mkdirSync(dirname(join(dir, rel)), { recursive: true });
    writeFileSync(join(dir, rel), text);
  };
  const read = (rel: string) => readFileSync(join(dir, rel), 'utf-8');
  const plan = (...names: AddonName[]) => planAdd(dir, addonsRoot, names, 'pnpm');

  beforeEach(() => {
    dir = mkdtempSync(join(tmpdir(), 'krate add é '));
  });
  afterEach(() => rmSync(dir, { recursive: true, force: true }));

  it('gives a scaffolded project the files --with gives a new one, in any order', () => {
    for (const template of ['react', 'krate'] as const) {
      for (const order of [['auth', 'drizzle', 'vitest'], ['vitest', 'drizzle', 'auth']] as AddonName[][]) {
        rmSync(dir, { recursive: true, force: true });
        writeFiles(dir, project(template, []));
        const kept: string[] = [];
        for (const name of order) {
          const p = plan(name);
          kept.push(...p.todo.filter((t) => t.includes('was left alone')).map((t) => t.split(' ')[0]));
          writeFiles(dir, p.files);
        }
        const whole = project(template, [...ADDON_NAMES]);
        expect(JSON.parse(read('package.json')).dependencies).toEqual(json(whole, 'package.json').dependencies);
        for (const [rel, content] of whole) {
          if (rel === 'src/auth.ts' || !/^(src\/|[a-z]+\.config)/.test(rel)) continue;
          expect(read(rel), rel).toBe(content);
        }
        // The first add-on wrote src/auth.ts without a database, and it stays.
        expect(kept).toEqual(order[0] === 'auth' ? ['src/auth.ts'] : []);
      }
    }
  });

  it('never changes a file of the project except package.json', () => {
    const own = { 'src/auth.ts': 'export const auth = 1;\n', '.gitignore': 'dist\n', '.env.example': 'A=\n', '.env': 'DATABASE_URL=x\n', 'vitest.config.ts': 'mine\n', 'src/pages/index.tsx': '' };
    for (const [rel, text] of Object.entries(own)) put(rel, text);
    put('package.json', '{\r\n\t"name": "x",\r\n\t"scripts": {\r\n\t\t"test": "node --test"\r\n\t},\r\n\t"dependencies": {\r\n\t\t"@krate/core": "workspace:*",\r\n\t\t"drizzle-orm": "^0.44.0"\r\n\t}\r\n}');
    const p = plan('auth', 'drizzle', 'vitest');
    for (const rel of Object.keys(own)) expect(p.files.has(rel), rel).toBe(false);

    const text = String(p.files.get('package.json'));
    expect(text).toMatch(/^\{\r\n\t"name": "x",\r\n/);
    expect(text.endsWith('}')).toBe(true);
    const pkg = JSON.parse(text);
    expect(pkg.dependencies).toMatchObject({ '@krate/auth': 'workspace:*', 'drizzle-orm': '^0.44.0' });
    expect(pkg.scripts).toMatchObject({ test: 'node --test', 'db:push': 'drizzle-kit push' });

    const todo = p.todo.join('\n');
    expect(todo).toContain('src/auth.ts exists and was left alone');
    expect(todo).toContain('"test": "vitest run"');
    expect(todo).toMatch(/Add these to \.env:[\s\S]*AUTH_SECRET=/);
    expect(todo).not.toContain('DATABASE_URL=file');
    expect(todo).toMatch(/Add these lines to \.gitignore:\n {4}\.env\n/);
    expect(todo).toContain('pnpm run db:push');
  });

  it('leaves the settings of a pnpm workspace to the user', () => {
    writeFiles(dir, project('react', []));
    expect(plan('drizzle').files.get('pnpm-workspace.yaml')).toContain('esbuild: false');
    put('pnpm-workspace.yaml', 'packages:\n  - apps/*\n');
    const p = plan('drizzle');
    expect(p.files.has('pnpm-workspace.yaml')).toBe(false);
    expect(p.todo.join('\n')).toContain('allowBuilds:\n      esbuild: false');
    put('pnpm-workspace.yaml', 'allowBuilds:\n  esbuild: true\n');
    expect(plan('drizzle').todo.join('\n')).not.toContain('allowBuilds');
  });

  it('has nothing to write the second time', () => {
    writeFiles(dir, project('krate', []));
    writeFiles(dir, plan('drizzle', 'vitest').files);
    const again = plan('drizzle', 'vitest');
    expect(again.files.size).toBe(0);
    expect(again.install).toBe(false);
  });

  it('refuses a folder that is no Krate project', () => {
    expect(() => plan('auth')).toThrow('no package.json');
    put('package.json', '{"dependencies":{"react":"19"}}');
    expect(() => plan('auth')).toThrow('does not depend on @krate/core');
    put('package.json', '{');
    expect(() => plan('auth')).toThrow('not valid JSON');
  });

  it('takes the package manager from the lockfile, also of a workspace', () => {
    put('pnpm-lock.yaml', '');
    put('apps/web/package.json', '{}');
    expect(projectPackageManager(join(dir, 'apps', 'web'))).toBe('pnpm');
    put('apps/web/bun.lock', '');
    expect(projectPackageManager(join(dir, 'apps', 'web'))).toBe('bun');
  });

  it('keeps the order of an unsorted list', () => {
    expect(Object.keys(addMissing({ b: '1', a: '1' }, { c: '1', a: '2' }))).toEqual(['b', 'a', 'c']);
    expect(addMissing({ a: '1', c: '1' }, { b: '2', a: '2' })).toEqual({ a: '1', b: '2', c: '1' });
  });

  it.skipIf(!existsSync(cli))('runs from the command line', () => {
    const run = (...args: string[]) => spawnSync(process.execPath, [cli, ...args], { cwd: dir, encoding: 'utf-8', stdio: ['ignore', 'pipe', 'pipe'] });
    expect(run('add').stderr).toContain('Use auth, drizzle, vitest or none');
    expect(run('add', 'tailwind').stderr).toContain('@import "tailwindcss"');
    expect(run('add', 'auth', '--template', 'krate').status).toBe(1);
    expect(run('add', 'auth').stderr).toContain('no package.json');
    expect(run('app', '-y', '--skip-install', '--no-git', '--with', 'vitest').status).toBe(0);
    dir = join(dir, 'app');
    const res = run('add', 'auth', 'drizzle', '--skip-install', '--use-bun');
    dir = dirname(dir);
    expect(res.stderr).toBe('');
    expect(res.stdout).toContain('src/db/index.ts');
    expect(res.stdout).toContain('Run `bun install`.');
    expect(run('other', '--with', 'nope').stderr).toContain('nope');
    expect(run('other', '--with', 'none', '--skip-install', '--no-git').status).toBe(0);
  });
});
