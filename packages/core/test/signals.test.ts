import { describe, expect, it } from 'vitest';
import { EventEmitter } from 'node:events';
import { spawn } from 'node:child_process';
import { forwardSignals, signalExitCode, FORWARDED_SIGNALS } from '../src/binary.js';

// A child that reports the signal it gets and exits 0, like the compiler's
// graceful shutdown.
const TRAP = `
for (const s of ['SIGINT', 'SIGTERM', 'SIGHUP']) process.on(s, () => { process.stdout.write(s); process.exit(0); });
process.stdout.write('ready');
setInterval(() => {}, 1000);
`;

function startTrap() {
  const child = spawn(process.execPath, ['-e', TRAP], { stdio: ['ignore', 'pipe', 'inherit'] });
  let out = '';
  const ready = new Promise<void>((resolve) => {
    child.stdout!.on('data', (d) => {
      out += String(d);
      if (out.startsWith('ready')) resolve();
    });
  });
  const exited = new Promise<number | null>((resolve) => child.on('close', (code) => resolve(code)));
  return { child, ready, exited, output: () => out.slice('ready'.length) };
}

describe.skipIf(process.platform === 'win32')('forwardSignals', () => {
  for (const sig of FORWARDED_SIGNALS) {
    it(`passes ${sig} sent to the wrapper on to the compiler`, async () => {
      const target = new EventEmitter();
      const t = startTrap();
      const unforward = forwardSignals(t.child, 'linux', target);
      await t.ready;
      target.emit(sig);
      expect(await t.exited).toBe(0);
      expect(t.output()).toBe(sig);
      unforward();
      expect(target.listenerCount(sig)).toBe(0);
    });
  }

  it('only keeps the wrapper waiting on Windows', async () => {
    const target = new EventEmitter();
    const t = startTrap();
    const unforward = forwardSignals(t.child, 'win32', target);
    await t.ready;
    expect(target.listenerCount('SIGINT')).toBe(1);
    target.emit('SIGINT');
    await new Promise((r) => setTimeout(r, 200));
    expect(t.child.exitCode).toBeNull();
    unforward();
    t.child.kill('SIGKILL');
    await t.exited;
  });
});

describe('signalExitCode', () => {
  it('maps a signal to the shell exit code', () => {
    if (process.platform !== 'win32') expect(signalExitCode('SIGTERM')).toBe(143);
    expect(signalExitCode('SIGINT')).toBe(130);
  });
});
