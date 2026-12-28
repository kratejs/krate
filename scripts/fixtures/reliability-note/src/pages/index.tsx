import { createEffect, createSignal } from '@krate/runtime';
import { load, save } from '../lib/note.host';

export default function Editor() {
  const [draft, setDraft] = createSignal('');
  const [status, setStatus] = createSignal('Loading');
  createEffect(async () => {
    setDraft(await load());
    setStatus('Loaded');
  });
  const commit = async () => {
    const value = draft();
    setStatus((await save(value)) === value ? 'Saved' : 'Mismatch');
  };
  return (
    <main>
      <h1>Editor</h1>
      <input id="note" aria-label="Note" value={draft()} onInput={(e) => setDraft(e.currentTarget.value)} />
      <button id="save" onClick={commit}>Save</button>
      <p id="status">{status()}</p>
      <Link id="review" href="/review">Review saved note</Link>
    </main>
  );
}
