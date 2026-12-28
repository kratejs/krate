import { createEffect } from '@krate/runtime';
import { getView } from '@krate/app/window';
import { blocked } from '../input';
import { tryFile } from '../access';

async function check() {
  const denied = await tryFile('note.txt');
  const before = location.pathname + location.search;
  location.assign(blocked);
  requestAnimationFrame(() => {
    const after = location.pathname + location.search;
    getView('main').post({ denied, before, after, text: document.querySelector('h2')!.textContent });
  });
}

export default function Log() {
  createEffect(() => {
    check().catch(e => getView('main').post({ error: String(e) }));
  });
  return <main><h2>Log</h2></main>;
}
