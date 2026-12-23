/**
 * Removes the directory of a smoke test. Windows keeps a directory while a
 * process works in it, and a program that was just killed takes a moment to go
 * with everything it started. What still holds it after two minutes was left
 * behind: that is an error, with the processes that may be it.
 */
import { spawnSync } from 'node:child_process';
import { rmSync } from 'node:fs';
import { setTimeout as sleep } from 'node:timers/promises';

const BUSY = new Set(['EBUSY', 'ENOTEMPTY', 'EPERM', 'EACCES']);

export async function removeDir(dir, { within = 120_000, remove = rmSync, processes = youngProcesses } = {}) {
  const start = Date.now();
  for (;;) {
    try {
      remove(dir, { recursive: true, force: true });
      return;
    } catch (e) {
      if (!BUSY.has(e.code)) throw e;
      if (Date.now() - start > within) {
        throw new Error(`${dir} is still in use (${e.code}). A program was left behind?\n${processes()}`, { cause: e });
      }
    }
    await sleep(250);
  }
}

/** The processes of the last hour with their parents. */
function youngProcesses() {
  const [program, args] = process.platform === 'win32'
    ? ['powershell', ['-NoProfile', '-Command', 'Get-CimInstance Win32_Process | Where-Object { $_.CreationDate -gt (Get-Date).AddHours(-1) } | Sort-Object CreationDate | Format-Table ProcessId, ParentProcessId, CreationDate, Name, CommandLine -AutoSize | Out-String -Width 220']]
    : ['ps', ['-eo', 'pid,ppid,etime,args']];
  const done = spawnSync(program, args, { encoding: 'utf8', timeout: 60_000 });
  return done.stdout || String(done.error ?? done.stderr);
}
