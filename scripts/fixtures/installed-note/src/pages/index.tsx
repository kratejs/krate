import { createEffect, createSignal } from '@krate/runtime';
import { quit } from '@krate/app/app';
import { load, save, observed } from '../lib/note.host';

export default function Note() {
  const [text, setText] = createSignal('Café 🦀 ');
  const [note, setNote] = createSignal('');
  // A release has no dev channel. Measure the hydrated page itself and
  // send the result through the same app-scoped host as the saved note.
  const errors: string[] = [];
  const record = (action: string) => {
    requestAnimationFrame(() => {
      const field = document.getElementById('text') as HTMLInputElement;
      const active = document.activeElement;
      observed(JSON.stringify({
        action,
        agent: navigator.userAgent,
        displayed: document.getElementById('saved')!.textContent,
        dom: document.querySelector('main')!.outerHTML,
        location: location.pathname + location.search + location.hash,
        focus: active?.id || active?.localName,
        value: field.value,
        selection: [field.selectionStart, field.selectionEnd],
        errors,
      }));
    });
  };
  const show = (value: string, action: string) => {
    setNote(value);
    record(action);
  };
  createEffect(() => {
    const log = console.error;
    console.error = (...args) => {
      errors.push(args.map(String).join(' '));
      log.apply(console, args);
    };
    window.addEventListener('error', (e) => errors.push(e.message));
    window.addEventListener('unhandledrejection', (e) => errors.push(String(e.reason)));
    document.addEventListener('keydown', (e) => {
      if (e.key === 'Escape') quit();
    });
    document.addEventListener('keyup', (e) => {
      if (e.key === 'Tab' || e.key === 'ArrowRight' || /^[abc]$/.test(e.key)) record(e.key);
    });
    load().then(value => show(value, 'loaded'));
  });

  return (
    <main style="font: 18px system-ui; padding: 22px; color: #153146; background: #f1f7fa">
      <h1>Desktop note</h1>
      <input id="text" aria-label="Note" style="color: #153146; background: white; padding: 6px" value={text()} onInput={(e) => setText(e.currentTarget.value)} />
      <button id="save" style="background: #156053; color: white; padding: 6px 16px" onClick={async () => show(await save(text()), 'saved')}>Save</button>
      <button style="background: white; color: #153146; padding: 6px 16px" onClick={() => quit()}>Quit</button>
      <p>Saved on this device</p>
      <p id="saved">{note()}</p>
    </main>
  );
}
