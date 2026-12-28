import { spawn } from 'node:child_process';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

const packages = join(dirname(fileURLToPath(import.meta.url)), '..', '..');
const typescript = dirname(createRequire(import.meta.url).resolve('typescript/package.json'));
const plugin = join(packages, 'ts-plugin');

// VS Code runs a TypeScript of its own. The one in this repository would find
// the plugin in the workspace, so the server is copied out of it.
let editor: string;
beforeAll(() => {
  editor = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate-editor-'));
  const lib = join(editor, 'typescript', 'lib');
  mkdirSync(lib, { recursive: true });
  for (const name of readdirSync(join(typescript, 'lib'))) {
    if (/^(_?tsserver|typescript)\.js$|^lib\..*d\.ts$/.test(name)) copyFileSync(join(typescript, 'lib', name), join(lib, name));
  }
  writeFileSync(join(editor, 'typescript', 'package.json'), readFileSync(join(typescript, 'package.json')));
});

afterAll(() => rmSync(editor, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 }));

/** The error codes tsserver reports for a file, started with the arguments VS Code passes. */
function diagnostics(app: string, file: string, probe: string[]): Promise<number[]> {
  return new Promise((resolve, reject) => {
    const args = [join(editor, 'typescript', 'lib', 'tsserver.js'), '--disableAutomaticTypingAcquisition'];
    if (probe.length > 0) args.push('--pluginProbeLocations', probe.join(','));
    const server = spawn(process.execPath, args, { cwd: app, stdio: ['pipe', 'pipe', 'ignore'] });
    const codes: number[] = [];
    let buffer = '';
    let seq = 0;
    const send = (command: string, body: unknown) => server.stdin.write(`${JSON.stringify({ seq: ++seq, type: 'request', command, arguments: body })}\n`);
    server.on('error', reject);
    server.stdout.on('data', (chunk) => {
      buffer += chunk;
      const lines = buffer.split(/\r?\n/);
      buffer = lines.pop() ?? '';
      for (const line of lines) {
        if (!line.startsWith('{')) continue;
        const message = JSON.parse(line);
        if (message.event === 'syntaxDiag' || message.event === 'semanticDiag') codes.push(...message.body.diagnostics.map((d: { code: number }) => d.code));
        if (message.event === 'requestCompleted') {
          server.kill();
          resolve(codes);
        }
      }
    });
    send('open', { file, fileContent: readFileSync(file, 'utf-8'), scriptKindName: 'TSX', projectRootPath: app });
    send('geterr', { delay: 0, files: [file] });
  });
}

describe.each([
  ['create-krate-app', 'base'],
  ['create-krate-docs', 'docs'],
])('editor settings of %s', (pkg, dir) => {
  const template = join(packages, pkg, 'templates', dir);
  const settings = JSON.parse(readFileSync(join(template, 'vscode', 'settings.json'), 'utf-8'));

  it('set the current names and the older ones alike', () => {
    expect(settings['js/ts.tsdk.path']).toBe('node_modules/typescript/lib');
    expect(settings['typescript.tsdk']).toBe(settings['js/ts.tsdk.path']);
    expect(settings['js/ts.tsdk.promptToUseWorkspaceVersion']).toBe(true);
    expect(settings['typescript.enablePromptUseWorkspaceTsdk']).toBe(true);
    expect(settings['typescript.tsserver.pluginPaths']).toEqual(settings['js/ts.tsserver.pluginPaths']);
    JSON.parse(readFileSync(join(template, 'vscode', 'extensions.json'), 'utf-8'));
  });

  it.skipIf(!existsSync(join(plugin, 'dist', 'index.js')))('make tsserver accept @server', { timeout: 60_000 }, async () => {
    const app = mkdtempSync(join(realpathSync.native(tmpdir()), 'krate editor é '));
    try {
      const installed = join(app, 'node_modules', '@krate', 'ts-plugin');
      mkdirSync(installed, { recursive: true });
      copyFileSync(join(plugin, 'dist', 'index.js'), join(installed, 'index.js'));
      copyFileSync(join(plugin, 'dist', 'plugin.js'), join(installed, 'plugin.js'));
      writeFileSync(join(installed, 'package.json'), '{"name":"@krate/ts-plugin","version":"0.0.0","main":"index.js"}');
      copyFileSync(join(template, 'tsconfig.json'), join(app, 'tsconfig.json'));
      const shared = join(app, 'node_modules', '@krate', 'tsconfig');
      mkdirSync(shared);
      for (const file of ['package.json', 'tsconfig.json']) copyFileSync(join(packages, 'tsconfig', file), join(shared, file));
      mkdirSync(join(app, 'src'));
      const file = join(app, 'src', 'stats.tsx');
      writeFileSync(file, '@server\nexport function Stats() { return null; }\nexport const real: string = 1;\n');
      const probe = settings['js/ts.tsserver.pluginPaths'].map((path: string) => join(app, path));
      const [without, withSettings] = await Promise.all([diagnostics(app, file, []), diagnostics(app, file, probe)]);
      expect(without).toContain(1206);
      expect(withSettings).toEqual([2322]);
    } finally {
      rmSync(app, { recursive: true, force: true, maxRetries: 5, retryDelay: 100 });
    }
  });
});
