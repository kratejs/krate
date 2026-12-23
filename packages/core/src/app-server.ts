import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { createServer, type AddressInfo } from 'node:net';
import { ensureExecutable, locateBinary, spawnFailure } from './binary.js';

export interface AppServer {
  url: string;
  output: () => string;
  stop: () => Promise<void>;
}

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

function launch(args: string[], dir: string, env: NodeJS.ProcessEnv) {
  const bin = locateBinary().path;
  ensureExecutable(bin);
  const child = spawn(bin, args, { cwd: dir, env: { ...process.env, ...env }, stdio: ['ignore', 'pipe', 'pipe'] });
  let output = '';
  const read = (chunk: Buffer) => {
    output = (output + chunk.toString()).slice(-20_000);
  };
  child.stdout.on('data', read);
  child.stderr.on('data', read);
  const ended = new Promise<string>((resolve) => {
    child.on('error', (err) => resolve(spawnFailure(err, bin)));
    child.on('close', (code, signal) => resolve(code === 0 ? '' : `krate ${args[0]} exited with ${signal ?? `code ${code}`}`));
  });
  return { child, ended, output: () => output };
}

export async function buildApp(dir: string, env: NodeJS.ProcessEnv = {}): Promise<void> {
  const { ended, output } = launch(['build'], dir, env);
  const failure = await ended;
  if (failure) throw new Error(`${failure}\n${output()}`);
}

function freePort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = createServer();
    server.on('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      server.close(() => resolve(port));
    });
  });
}

async function stop(child: ChildProcess, ended: Promise<string>): Promise<void> {
  if (child.exitCode !== null || child.signalCode !== null) return;
  if (process.platform === 'win32') spawnSync('taskkill', ['/pid', String(child.pid), '/t', '/f'], { stdio: 'ignore' });
  else child.kill('SIGTERM');
  const timer = setTimeout(() => child.kill('SIGKILL'), 5000);
  await ended;
  clearTimeout(timer);
}

export async function startApp(dir: string, env: NodeJS.ProcessEnv = {}, timeout = 60_000): Promise<AppServer> {
  const port = await freePort();
  const url = `http://127.0.0.1:${port}`;
  const { child, ended, output } = launch(['start', '--port', String(port), '--host', '127.0.0.1'], dir, env);
  let failure: string | undefined;
  void ended.then((message) => {
    failure = message || 'krate start exited';
  });
  const end = Date.now() + timeout;
  for (;;) {
    if (failure !== undefined) throw new Error(`${failure}\n${output()}`);
    const left = end - Date.now();
    if (left <= 0) {
      await stop(child, ended);
      throw new Error(`The app did not answer on ${url} within ${timeout / 1000} seconds\n${output()}`);
    }
    // The server names its address once the port is its own.
    if (output().includes(url)) {
      try {
        await (await fetch(url, { redirect: 'manual', signal: AbortSignal.timeout(left) })).arrayBuffer();
        return { url, output, stop: () => stop(child, ended) };
      } catch {
        // Not ready yet, or out of time.
      }
    }
    await pause(Math.min(100, left));
  }
}
