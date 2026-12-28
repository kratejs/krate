import { createEffect, createSignal } from '@krate/runtime';
import { load } from '../lib/note.host';

export default function Review() {
  const [note, setNote] = createSignal('');
  createEffect(async () => setNote(await load()));
  return (
    <main>
      <h1>Saved note</h1>
      <p id="saved">{note()}</p>
      <Link id="edit" href="/">Back to editor</Link>
    </main>
  );
}
