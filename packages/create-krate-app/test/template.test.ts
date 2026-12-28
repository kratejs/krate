import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { Readable, Writable } from 'node:stream';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { templateDestRel, writeFiles } from '../src/files.js';
import { detectPackageManager, rewriteCommands, type PackageManager } from '../src/pm.js';
import { askYesNo, isInteractive } from '../src/prompt.js';
import { mcpConfig, parseTemplate, parseTemplateAnswer, projectFiles, type TemplateName } from '../src/template.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const templatesRoot = join(__dirname, '..', 'templates');
const cli = join(__dirname, '..', 'dist', 'index.js');
const vars = {
  __PROJECT_NAME__: 'demo-app',
  __PROJECT_DISPLAY_NAME__: 'Demo App',
  __KRATE_VERSION__: '^0.5.0',
};

function scaffold(name: TemplateName, fn: (dest: string) => void, packageManager: PackageManager = 'npm'): void {
  const dest = mkdtempSync(join(tmpdir(), 'create-krate-app-test-'));
  try {
    writeFiles(dest, projectFiles(templatesRoot, { template: name, packageManager, targetDir: dest, vars }));
    fn(dest);
  } finally {
    rmSync(dest, { recursive: true, force: true });
  }
}

const read = (dest: string, rel: string) => readFileSync(join(dest, rel), 'utf-8');

describe('template dotfile renames', () => {
  it('restores the leading dot for gitignore', () => {
    expect(templateDestRel('gitignore')).toBe('.gitignore');
    expect(templateDestRel('env.example')).toBe('.env.example');
    expect(templateDestRel('vscode/settings.json')).toBe('.vscode/settings.json');
    expect(templateDestRel('src\\pages\\index.tsx')).toBe('src/pages/index.tsx');
    expect(templateDestRel('src/vscode/index.tsx')).toBe('src/vscode/index.tsx');
  });

  it.each(['react', 'krate'] as const)('%s scaffolds .gitignore, AGENTS.md and a CLAUDE.md that imports it', (name) => {
    scaffold(name, (dest) => {
      expect(existsSync(join(dest, '.gitignore'))).toBe(true);
      expect(existsSync(join(dest, 'gitignore'))).toBe(false);

      const agents = read(dest, 'AGENTS.md');
      expect(agents).toContain('Demo App');
      expect(agents).toContain('krate mcp install');

      expect(read(dest, 'CLAUDE.md').split('\n')).toContain('@AGENTS.md');
      expect(read(dest, 'package.json')).not.toContain('__');
    });
  });
});

describe('templates', () => {
  it('react uses React idioms with @types/react and the ambient bridge', () => {
    scaffold('react', (dest) => {
      const counter = read(dest, 'src/components/Counter.tsx');
      expect(counter).toContain("import { useState } from 'react'");
      expect(counter).toContain('className=');
      expect(counter).not.toContain('createSignal');
      expect(counter).not.toMatch(/\bclass=/);
      expect(read(dest, 'src/krate-react.d.ts')).toContain('import "@krate/runtime/react-types";');
      const pkg = JSON.parse(read(dest, 'package.json'));
      expect(pkg.devDependencies['@types/react']).toMatch(/^\^19/);
      expect(JSON.parse(read(dest, 'tsconfig.json')).extends).toBe('@krate/tsconfig');
      expect(pkg.devDependencies['@krate/tsconfig']).toBe('^0.5.0');
      expect(read(dest, 'AGENTS.md')).toContain('Typechecking works out of the box');
      for (const page of ['index', 'about', '404', '_layout']) {
        expect(read(dest, `src/pages/${page}.tsx`)).not.toMatch(/\bclass=/);
      }
    });
  });

  it('krate uses signals and native class, with no React types', () => {
    scaffold('krate', (dest) => {
      const counter = read(dest, 'src/components/Counter.tsx');
      expect(counter).toContain("createSignal } from '@krate/runtime'");
      expect(counter).toMatch(/\bclass=/);
      expect(counter).not.toContain('className=');
      expect(existsSync(join(dest, 'src/krate-react.d.ts'))).toBe(false);
      expect(JSON.parse(read(dest, 'package.json')).devDependencies['@types/react']).toBeUndefined();
      expect(read(dest, 'AGENTS.md')).toContain('Native signals are the convention');
    });
  });

  it('both templates ship the same files apart from the React bridge', () => {
    const files = (name: TemplateName) => {
      const out: string[] = [];
      scaffold(name, (dest) => {
        const walk = (d: string, pre: string): void => {
          for (const e of readdirSync(d, { withFileTypes: true })) {
            if (e.isDirectory()) walk(join(d, e.name), `${pre}${e.name}/`);
            else out.push(`${pre}${e.name}`);
          }
        };
        walk(dest, '');
      });
      return out.sort();
    };
    expect(files('react').filter((f) => f !== 'src/krate-react.d.ts')).toEqual(files('krate'));
  });
});

describe('package manager commands', () => {
  it('writes the docs of a project for the chosen package manager', () => {
    for (const pm of ['npm', 'pnpm', 'yarn', 'bun'] as const) {
      scaffold('react', (dest) => {
        const readme = read(dest, 'README.md');
        for (const script of Object.keys(JSON.parse(read(dest, 'package.json')).scripts)) {
          expect(readme).toContain(`${pm} run ${script}`);
        }
        expect(readme).toContain(`${pm} install\n`);
        const agents = read(dest, 'AGENTS.md');
        expect(agents).toContain(`${pm} run check`);
        // What .mcp.json runs does not depend on the package manager.
        expect(agents).toContain('npx --no krate mcp');
        if (pm !== 'npm') expect(`${readme}${agents}`).not.toMatch(/\bnpm (run|install|i)\b|npx krate/);
      }, pm);
    }
  });

  it('keeps other words that contain npm', () => {
    expect(rewriteCommands('https://www.npmjs.com npm packages, npm i -D x, npx krate mcp', 'bun')).toBe(
      'https://www.npmjs.com npm packages, bun add -d x, bunx krate mcp',
    );
  });

  it('reads the launcher from the user agent', () => {
    expect(detectPackageManager('pnpm/11.9.0 npm/? node/v24')).toBe('pnpm');
    expect(detectPackageManager('yarn/4.9.1 npm/? node/v24')).toBe('yarn');
    expect(detectPackageManager('bun/1.3.0 npm/? node/v24')).toBe('bun');
    expect(detectPackageManager('')).toBe('npm');
  });

  it('gives yarn a node_modules folder', () => {
    scaffold('react', (dest) => {
      expect(read(dest, '.yarnrc.yml')).toBe('nodeLinker: node-modules\n');
      expect(read(dest, '.gitignore')).toContain('.yarn/install-state.gz');
    }, 'yarn');
    scaffold('react', (dest) => expect(existsSync(join(dest, '.yarnrc.yml'))).toBe(false), 'pnpm');
  });

  it('makes a yarn project its own root, except in a workspace', () => {
    const above = mkdtempSync(join(tmpdir(), 'create-krate-yarn-'));
    const lock = () => projectFiles(templatesRoot, { template: 'react', packageManager: 'yarn', targetDir: join(above, 'apps', 'web'), vars }).get('yarn.lock');
    try {
      expect(lock()).toBe('');
      writeFileSync(join(above, 'package.json'), '{"name":"stray"}');
      expect(lock()).toBe('');
      writeFileSync(join(above, 'package.json'), '{"workspaces":["apps/*"]}');
      expect(lock()).toBeUndefined();
    } finally {
      rmSync(above, { recursive: true, force: true });
    }
  });
});

describe('ignored files', () => {
  const hasGit = spawnSync('git', ['--version']).status === 0;

  it.skipIf(!hasGit).each([
    ['create-krate-app', 'base'],
    ['create-krate-docs', 'docs'],
  ])('%s keeps secrets out of git and the shared files in', (pkg, dir) => {
    const dest = mkdtempSync(join(tmpdir(), 'create-krate-ignore-'));
    try {
      spawnSync('git', ['init', '--quiet'], { cwd: dest });
      const template = join(__dirname, '..', '..', pkg, 'templates', dir);
      writeFileSync(join(dest, '.gitignore'), readFileSync(join(template, 'gitignore')));
      expect(existsSync(join(template, 'env.example'))).toBe(true);
      const ignored = (path: string) => spawnSync('git', ['check-ignore', '--quiet', path], { cwd: dest }).status === 0;
      for (const path of ['.env', '.env.local', '.env.production', '.vscode/launch.json', '.idea/x', 'dist/a', '.krate/a']) {
        expect(ignored(path), path).toBe(true);
      }
      for (const path of ['.env.example', '.vscode/settings.json', '.vscode/extensions.json', 'src/env.ts']) {
        expect(ignored(path), path).toBe(false);
      }
    } finally {
      rmSync(dest, { recursive: true, force: true });
    }
  });
});

describe('copies in create-krate-docs', () => {
  it.each(['escape', 'files', 'git', 'names', 'pm', 'prompt', 'spawn', 'target', 'version'])('%s.ts is the same file', (name) => {
    const other = join(__dirname, '..', '..', 'create-krate-docs', 'src', `${name}.ts`);
    expect(readFileSync(other, 'utf-8')).toBe(readFileSync(join(__dirname, '..', 'src', `${name}.ts`), 'utf-8'));
  });
});

describe('tailwind', () => {
  const css = (dir: string) => readFileSync(join(templatesRoot, dir, 'src/styles/global.css'), 'utf-8');

  it('sets up the theme for either template and changes nothing without the flag', () => {
    for (const template of ['react', 'krate'] as const) {
      const files = (tailwind: boolean) => projectFiles(templatesRoot, { template, packageManager: 'npm', targetDir: tmpdir(), vars, tailwind });
      expect(files(true).get('src/styles/global.css')).toContain('@import "tailwindcss";');
      expect(files(false).get('src/styles/global.css')).toBe(css('base'));
      expect([...files(true).keys()].sort()).toEqual([...files(false).keys()].sort());
      expect(JSON.parse(String(files(true).get('.vscode/extensions.json'))).recommendations).toEqual(['bradlc.vscode-tailwindcss']);
      expect(String(files(false).get('.vscode/settings.json'))).not.toContain('unknownAtRules');
    }
  });

  it('styles the same classes as the plain stylesheet, and defines every variable it reads', () => {
    const classes = (text: string) => [...new Set(text.match(/^ *\.[a-z][\w-]*/gm)?.map((c) => c.trim()))].sort();
    expect(classes(css('tailwind'))).toEqual(classes(css('base')));
    for (const [, name] of css('tailwind').matchAll(/var\((--[\w-]+)\)/g)) expect(css('tailwind')).toContain(`${name}:`);
  });
});

describe('questions', () => {
  it('are off in CI and without a terminal', () => {
    const tty = { isTTY: true };
    expect(isInteractive(tty, tty, {})).toBe(true);
    expect(isInteractive(tty, tty, { CI: 'false' })).toBe(true);
    expect(isInteractive(tty, tty, { CI: 'true' })).toBe(false);
    expect(isInteractive({}, tty, {})).toBe(false);
    expect(isInteractive(tty, {}, {})).toBe(false);
  });

  it('take yes, no and an empty answer', async () => {
    const answer = (text: string) => askYesNo('?', Readable.from([text]), new Writable({ write: (_c, _e, done) => done() }));
    expect(await answer('y\n')).toBe(true);
    expect(await answer('YES\n')).toBe(true);
    expect(await answer('n\n')).toBe(false);
    expect(await answer('\n')).toBe(false);
    expect(await answer('')).toBe(false);
  });
});

describe('template selection', () => {
  it('parses names and interactive answers', () => {
    expect(parseTemplate('react')).toBe('react');
    expect(parseTemplate('KRATE')).toBe('krate');
    expect(parseTemplate('vue')).toBeUndefined();
    expect(parseTemplateAnswer('')).toBe('react');
    expect(parseTemplateAnswer('1')).toBe('react');
    expect(parseTemplateAnswer('2')).toBe('krate');
    expect(parseTemplateAnswer('krate')).toBe('krate');
    expect(parseTemplateAnswer('3')).toBe('dashboard');
    expect(parseTemplateAnswer('4')).toBeUndefined();
    expect(parseTemplateAnswer('0')).toBeUndefined();
  });
});

describe('cli', () => {
  const run = (args: string[]) => {
    const dir = mkdtempSync(join(tmpdir(), 'create-krate-app-cli-'));
    const res = spawnSync(process.execPath, [cli, ...args], { cwd: dir, encoding: 'utf-8', stdio: ['ignore', 'pipe', 'pipe'] });
    return { dir, res };
  };
  const has = existsSync(cli);

  it.skipIf(!has)('defaults to react without a TTY', () => {
    const { dir, res } = run(['app', '--skip-install', '--no-git']);
    try {
      expect(res.status).toBe(0);
      expect(existsSync(join(dir, 'app/src/krate-react.d.ts'))).toBe(true);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });

  it.skipIf(!has)('honours --template and -t', () => {
    for (const args of [['--template', 'krate'], ['-t', 'krate'], ['--template=krate']]) {
      const { dir, res } = run(['app', ...args, '--skip-install', '--no-git']);
      try {
        expect(res.status).toBe(0);
        expect(existsSync(join(dir, 'app/src/krate-react.d.ts'))).toBe(false);
        expect(read(join(dir, 'app'), 'src/components/Counter.tsx')).toContain('createSignal');
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  });

  it.skipIf(!has)('rejects an invalid or missing template value', () => {
    for (const args of [['--template', 'vue'], ['-t'], ['--template=']]) {
      const { dir, res } = run(['app', ...args, '--skip-install', '--no-git']);
      try {
        expect(res.status).toBe(1);
        expect(res.stderr).toContain('react, krate, dashboard');
        expect(existsSync(join(dir, 'app'))).toBe(false);
      } finally {
        rmSync(dir, { recursive: true, force: true });
      }
    }
  });

  it.skipIf(!has)('lists --template in --help', () => {
    const { dir, res } = run(['--help']);
    rmSync(dir, { recursive: true, force: true });
    expect(res.stdout).toContain('--template');
  });
});

describe('mcpConfig', () => {
  it('starts the local krate through npx without installing', () => {
    expect(JSON.parse(mcpConfig('linux'))).toEqual({
      mcpServers: {
        krate: {
          command: 'npx',
          args: ['--no', 'krate', 'mcp', '--allow-tasks', 'typecheck'],
        },
      },
    });
  });

  it('wraps npx in cmd /c on Windows', () => {
    expect(JSON.parse(mcpConfig('win32'))).toEqual({
      mcpServers: {
        krate: {
          command: 'cmd',
          args: ['/c', 'npx', '--no', 'krate', 'mcp', '--allow-tasks', 'typecheck'],
        },
      },
    });
  });
});
