import { readFileSync } from 'node:fs';
import { join, dirname } from 'node:path';
import { fileURLToPath } from 'node:url';
import { spawn } from 'node:child_process';
import { execBinary, exitLikeChild, printVersion, scaffoldTag } from './binary.js';
import { commandSpec } from './spawn.js';

const __dirname = dirname(fileURLToPath(import.meta.url));
const version = JSON.parse(
  readFileSync(join(__dirname, '..', 'package.json'), 'utf-8'),
).version;

// scaffold delegates `krate init` / `krate create` to create-krate-app, the
// official scaffold CLI. It lives in the JS wrapper (not the Go binary) so it
// works on every platform and follows the core package's release channel.
function scaffold(args: string[]): Promise<void> {
  return new Promise((resolve, reject) => {
    const npxArgs = ['--yes', 'create-krate-app@' + scaffoldTag(version), ...args.slice(1)];

    const spec = commandSpec('npx', npxArgs);
    const proc = spawn(spec.command, spec.args, { stdio: 'inherit', shell: spec.shell });
    proc.on('close', (code) => {
      if (code === 0) resolve();
      else {
        const err = new Error(`create-krate-app exited with code ${code}`) as Error & { exitCode?: number };
        err.exitCode = code ?? 1;
        reject(err);
      }
    });
    proc.on('error', (err) => {
      reject(new Error(`Failed to run create-krate-app: ${err.message}`));
    });
  });
}

async function main() {
  const args = process.argv.slice(2);

  const cmd = args[0];

  // The wrapper owns `init` and `create` only. Everything else, no command at
  // all included, goes to the compiler, whose help is the one list of commands.
  switch (cmd) {
    case 'init':
    case 'create':
      try {
        await scaffold(args);
      } catch (err: any) {
        console.error(err.message);
        process.exit(err.exitCode || 1);
      }
      break;
    case 'version':
      try {
        await printVersion(args, version);
      } catch (err: any) {
        console.error(err.message);
        process.exit(1);
      }
      break;
    default:
      try {
        await execBinary(args, undefined, version);
      } catch (err: any) {
        // A signal stop is the expected way to end `krate dev`/`start`.
        if (!err.signal) console.error(err.message);
        exitLikeChild(err);
      }
  }
}

main();
