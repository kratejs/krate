import { exists, readText, writeText } from '@krate/app/fs';

export async function load(): Promise<string> {
  return (await exists('note.txt')) ? await readText('note.txt') : '';
}

export async function save(text: string): Promise<string> {
  await writeText('note.txt', text);
  return await readText('note.txt');
}
