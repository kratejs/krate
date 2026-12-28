import { isKrateError } from '@krate/app';
import { readText, writeText } from '@krate/app/fs';

// Exercise the same SDK calls in the main view and the narrower log view.
export async function tryFile(path: string) {
  const denied = [];
  for (const attempt of [() => readText(path), () => writeText(path, 'changed')]) {
    try {
      await attempt();
    } catch (e) {
      if (!isKrateError(e)) throw e;
      denied.push({ code: e.code, data: e.data });
    }
  }
  return denied;
}
