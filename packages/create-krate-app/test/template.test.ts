import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import { copyTemplate, templateDestRel } from '../src/template.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const appTemplateDir = join(__dirname, '..', 'templates', 'app');

describe('template dotfile renames', () => {
  it('restores leading dots for gitignore and mcp.json', () => {
    expect(templateDestRel('gitignore')).toBe('.gitignore');
    expect(templateDestRel('mcp.json')).toBe('.mcp.json');
    expect(templateDestRel('src/pages/index.tsx')).toBe('src/pages/index.tsx');
  });

  it('scaffolds .gitignore and .mcp.json into the destination directory', () => {
    const dest = mkdtempSync(join(tmpdir(), 'create-krate-app-test-'));
    try {
      copyTemplate(appTemplateDir, dest, {
        __PROJECT_NAME__: 'demo-app',
        __PROJECT_DISPLAY_NAME__: 'Demo App',
        __KRATE_VERSION__: '^0.5.0',
      });

      expect(existsSync(join(dest, '.gitignore'))).toBe(true);
      expect(existsSync(join(dest, 'gitignore'))).toBe(false);
      expect(existsSync(join(dest, '.mcp.json'))).toBe(true);
      expect(existsSync(join(dest, 'mcp.json'))).toBe(false);

      const mcp = JSON.parse(readFileSync(join(dest, '.mcp.json'), 'utf-8'));
      expect(mcp).toEqual({
        mcpServers: {
          krate: {
            command: 'krate',
            args: ['mcp'],
          },
        },
      });

      const agents = readFileSync(join(dest, 'AGENTS.md'), 'utf-8');
      expect(agents).toContain('Demo App');
      expect(agents).toContain('krate mcp install');
    } finally {
      rmSync(dest, { recursive: true, force: true });
    }
  });
});
