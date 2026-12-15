import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, readdirSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import {
  copyScaffold,
  mcpConfig,
  parseTemplate,
  parseTemplateAnswer,
  templateDestRel,
  type TemplateName,
} from '../src/template.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const templatesRoot = join(__dirname, '..', 'templates');
const cli = join(__dirname, '..', 'dist', 'index.js');
const vars = {
  __PROJECT_NAME__: 'demo-app',
  __PROJECT_DISPLAY_NAME__: 'Demo App',
  __KRATE_VERSION__: '^0.5.0',
};

function scaffold(name: TemplateName, fn: (dest: string) => void): void {
  const dest = mkdtempSync(join(tmpdir(), 'create-krate-app-test-'));
  try {
    copyScaffold(templatesRoot, name, dest, vars);
    fn(dest);
  } finally {
    rmSync(dest, { recursive: true, force: true });
  }
}

const read = (dest: string, rel: string) => readFileSync(join(dest, rel), 'utf-8');

describe('template dotfile renames', () => {
  it('restores the leading dot for gitignore', () => {
    expect(templateDestRel('gitignore')).toBe('.gitignore');
    expect(templateDestRel('src/pages/index.tsx')).toBe('src/pages/index.tsx');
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
      expect(JSON.parse(read(dest, 'tsconfig.json')).compilerOptions.jsxImportSource).toBe('@krate/runtime');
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

describe('template selection', () => {
  it('parses names and interactive answers', () => {
    expect(parseTemplate('react')).toBe('react');
    expect(parseTemplate('KRATE')).toBe('krate');
    expect(parseTemplate('vue')).toBeUndefined();
    expect(parseTemplateAnswer('')).toBe('react');
    expect(parseTemplateAnswer('1')).toBe('react');
    expect(parseTemplateAnswer('2')).toBe('krate');
    expect(parseTemplateAnswer('krate')).toBe('krate');
    expect(parseTemplateAnswer('3')).toBeUndefined();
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
        expect(res.stderr).toContain('react, krate');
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
