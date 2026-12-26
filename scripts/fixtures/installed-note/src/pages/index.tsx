import { createEffect, createSignal } from '@krate/runtime';
import { quit } from '@krate/app/app';
import { load, save, observed } from '../lib/note.host';

export default function Note() {
  const [text, setText] = createSignal('Café 🦀 ');
  const [note, setNote] = createSignal('');
  const show = (value: string) => {
    setNote(value);
    requestAnimationFrame(() => {
      // Read the actual hydrated DOM after the host round trip.
      observed(JSON.stringify({
        agent: navigator.userAgent,
        displayed: document.getElementById('saved')!.textContent,
      }));
    });
  };
  createEffect(() => {
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') quit();
    });
    load().then(show);
  });

  return (
    <main style="font: 18px system-ui; padding: 22px; color: #153146; background: #f1f7fa">
      <h1>Desktop note</h1>
      <input id="text" style="color: #153146; background: white; padding: 6px" value={text()} onInput={(e) => setText(e.currentTarget.value)} />
      <button id="save" style="background: #156053; color: white; padding: 6px 16px" onClick={async () => show(await save(text()))}>Save</button>
      <button style="background: white; color: #153146; padding: 6px 16px" onClick={() => quit()}>Quit</button>
      <p>Saved on this device</p>
      <p id="saved">{note()}</p>
    </main>
  );
}
