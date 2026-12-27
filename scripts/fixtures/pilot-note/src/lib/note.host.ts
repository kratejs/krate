import { exists, readText, writeText } from '@krate/app/fs';

export async function load(): Promise<string | null> {
  return await exists('note.txt') ? await readText('note.txt') : null;
}

export async function save(value: string): Promise<string> {
  await writeText('note.txt', value);
  return await readText('note.txt');
}

// A second, independent host round trip. An unreadable file or a failed
// write must leave the previous installation available for recovery.
export async function opened(value: string | null): Promise<boolean> {
  if (await load() !== value) return false;
  await writeText('opened.txt', 'ok');
  return true;
}

// Only the hydrated upgrade path calls this, after markHealthy resolves.
// A settled state alone can also mean the updater ignored stale metadata.
export async function confirmed(version: string): Promise<void> {
  if (await exists('confirmed.txt') && await readText('confirmed.txt') === version) {
    throw new Error('Repeated update confirmation');
  }
  await writeText('confirmed.txt', version);
}
