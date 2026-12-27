import { onMount } from '@krate/runtime';
import { setZoom, zoom } from '@krate/app/page';
import './note.css';

export default function KeyboardNote() {
  onMount(() => {
    const editor = document.querySelector<HTMLTextAreaElement>('#editor')!;
    const form = document.querySelector<HTMLFormElement>('#note-form')!;
    const error = document.querySelector<HTMLElement>('#note-error')!;
    const saved = document.querySelector<HTMLOutputElement>('#saved')!;
    const dialog = document.querySelector<HTMLDialogElement>('#help-dialog')!;
    const tabs = Array.from(document.querySelectorAll<HTMLButtonElement>('[role=tab]'));
    const cells = Array.from(document.querySelectorAll<HTMLElement>('[role=gridcell]'));

    editor.addEventListener('invalid', (event) => {
      event.preventDefault();
      editor.setAttribute('aria-invalid', 'true');
      error.textContent = 'Enter a note before saving.';
      editor.focus();
    });
    editor.addEventListener('input', () => {
      if (editor.value && editor.hasAttribute('aria-invalid')) {
        editor.removeAttribute('aria-invalid');
        error.textContent = '';
      }
    });
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      saved.textContent = editor.value;
    });

    // Roving tabindex for the tab list. Arrow keys select and focus a tab.
    tabs.forEach((tab, index) => {
      function select() {
        for (const other of tabs) {
          const active = other === tab;
          other.tabIndex = active ? 0 : -1;
          other.setAttribute('aria-selected', String(active));
          document.getElementById(other.getAttribute('aria-controls')!)!.hidden = !active;
        }
      }

      tab.addEventListener('click', select);
      tab.addEventListener('keydown', (event) => {
        if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
        event.preventDefault();
        const next = tabs[(index + (event.key === 'ArrowRight' ? 1 : -1) + tabs.length) % tabs.length];
        next.click();
        next.focus();
      });
    });

    // The grid has one Tab stop. Arrow keys move within its two rows.
    cells.forEach((cell, index) => {
      cell.addEventListener('keydown', (event) => {
        const col = index % 2;
        const row = Math.floor(index / 2);
        let next = index;
        if (event.key === 'ArrowLeft' && col === 1) next -= 1;
        if (event.key === 'ArrowRight' && col === 0) next += 1;
        if (event.key === 'ArrowUp' && row === 1) next -= 2;
        if (event.key === 'ArrowDown' && row === 0) next += 2;
        if (next === index) return;
        event.preventDefault();
        cell.tabIndex = -1;
        cells[next].tabIndex = 0;
        cells[next].focus();
      });
    });

    document.querySelector('#help')!.addEventListener('click', () => dialog.showModal());
    document.querySelector('#done')!.addEventListener('click', () => dialog.close());
    document.querySelector('#edit')!.addEventListener('click', () => editor.focus());
    dialog.addEventListener('cancel', () => { dialog.dataset.dismissed = 'escape'; });
    // The driver sets zoom through this fixture's declared page capability.
    Object.assign(globalThis, {
      async keyboardNoteZoom(factor: number) {
        await setZoom(factor);
        return zoom();
      },
    });
    document.querySelector('main')!.setAttribute('data-ready', '');
  });

  return (
    <main>
      <h1>Draft workspace</h1>
      <div role="tablist" aria-label="Workspace panes">
        <button type="button" role="tab" id="note-tab" aria-controls="note-pane" aria-selected="true">Note</button>
        <button type="button" role="tab" id="table-tab" aria-controls="table-pane" aria-selected="false" tabIndex={-1}>Table</button>
      </div>
      <button type="button" id="help">Keyboard help</button>
      <section role="tabpanel" aria-labelledby="note-tab" id="note-pane">
        <form id="note-form">
          <label for="editor">Note text</label>
          <textarea id="editor" rows={3} required aria-describedby="note-error" />
          <div id="note-error" role="alert" aria-live="assertive" />
          <button id="save" type="submit">Save note</button>
          <button id="edit" type="button">Edit note</button>
        </form>
        <p>Saved note</p>
        <output id="saved" aria-live="polite" />
      </section>
      <section role="tabpanel" aria-labelledby="table-tab" id="table-pane" hidden>
        <table role="grid" aria-label="Draft schedule">
          <thead>
            <tr><th scope="col">Day</th><th scope="col">Draft</th></tr>
          </thead>
          <tbody>
            <tr><td role="gridcell" id="mon" tabIndex={0}>Monday</td><td role="gridcell" id="mon-draft" tabIndex={-1}>Outline</td></tr>
            <tr><td role="gridcell" id="tue" tabIndex={-1}>Tuesday</td><td role="gridcell" id="tue-draft" tabIndex={-1}>Review</td></tr>
          </tbody>
        </table>
      </section>
      <dialog id="help-dialog" aria-labelledby="help-title">
        <h2 id="help-title">Keyboard help</h2>
        <button id="done" type="button">Done</button>
        <a id="help-link" href="#help-title">About these shortcuts</a>
      </dialog>
    </main>
  );
}
