import { existsSync, mkdirSync, readFileSync, renameSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

export async function runOnce(dir: string, work: () => Promise<void>, timeout = 600_000): Promise<void> {
  const result = join(dir, 'result');
  mkdirSync(join(dir, '..'), { recursive: true });
  let first = true;
  try {
    mkdirSync(dir);
  } catch (err) {
    // Only a folder that is there means that another worker builds.
    if ((err as NodeJS.ErrnoException).code !== 'EEXIST') throw err;
    first = false;
  }
  if (first) {
    let message = '';
    try {
      await work();
    } catch (err) {
      message = (err as Error).message || 'failed';
    }
    writeFileSync(`${result}.tmp`, message);
    renameSync(`${result}.tmp`, result);
  }
  const end = Date.now() + timeout;
  while (!existsSync(result)) {
    if (Date.now() > end) throw new Error('Timed out waiting for another worker to build the app');
    await pause(100);
  }
  const message = readFileSync(result, 'utf-8');
  if (message) throw new Error(message);
}
