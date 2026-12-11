import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { copyTemplate, mcpConfig, templateDestRel } from '../src/template.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const appTemplateDir = join(__dirname, '..', 'templates', 'app');

describe('template dotfile renames', () => {
  it('restores the leading dot for gitignore', () => {
    expect(templateDestRel('gitignore')).toBe('.gitignore');
    expect(templateDestRel('src/pages/index.tsx')).toBe('src/pages/index.tsx');
  });

  it('scaffolds .gitignore and an AGENTS.md that points at krate mcp install, and a CLAUDE.md that imports it', () => {
    const dest = mkdtempSync(join(tmpdir(), 'create-krate-app-test-'));
    try {
      copyTemplate(appTemplateDir, dest, {
        __PROJECT_NAME__: 'demo-app',
        __PROJECT_DISPLAY_NAME__: 'Demo App',
        __KRATE_VERSION__: '^0.5.0',
      });

      expect(existsSync(join(dest, '.gitignore'))).toBe(true);
      expect(existsSync(join(dest, 'gitignore'))).toBe(false);

      const agents = readFileSync(join(dest, 'AGENTS.md'), 'utf-8');
      expect(agents).toContain('Demo App');
      expect(agents).toContain('krate mcp install');

      const claude = readFileSync(join(dest, 'CLAUDE.md'), 'utf-8');
      expect(claude.split('\n')).toContain('@AGENTS.md');
    } finally {
      rmSync(dest, { recursive: true, force: true });
    }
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
