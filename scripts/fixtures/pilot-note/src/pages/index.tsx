import { createEffect, createSignal } from '@krate/runtime';
import { markHealthy, status } from '@krate/app/updater';
import { quit } from '@krate/app/app';
import { confirmed, load, opened, save } from '../lib/note.host';

export default function Note() {
  const [text, setText] = createSignal('');
  const [message, setMessage] = createSignal('Opening');
  const [ready, setReady] = createSignal(false);
  let started = false;
  async function start() {
    const data = await load();
    const value = data ?? '';
    setText(value);
    await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
    const editor = document.getElementById('note') as HTMLInputElement;
    if (!editor || editor.value !== value || !(await opened(data))) {
      throw new Error('The saved note could not be verified');
    }
    const update = await status();
    if (update.unconfirmed) {
      // A new installation may start empty. An upgrade of this pilot
      // must be able to reopen the enrolled note, even when it is blank.
      if (data === null) throw new Error('Saved note missing after update');
      await markHealthy();
      await confirmed(update.version);
    }
    setReady(true);
    setMessage('Ready');
  }
  createEffect(() => {
    if (started) return;
    started = true;
    start().catch(() => setMessage('Could not open this note'));
  });

  return (
    <main>
      <h1>Pilot Note</h1>
      <input id="note" aria-label="Note" disabled={!ready()} value={text()} onInput={e => setText(e.currentTarget.value)} />
      <button id="save" disabled={!ready()} onClick={async () => {
        try {
          setText(await save(text()));
          setMessage('Saved');
        } catch {
          setMessage('Could not save this note');
        }
      }}>Save</button>
      <button onClick={() => quit()}>Quit</button>
      <p role="status" id="state">{message()}</p>
    </main>
  );
}
