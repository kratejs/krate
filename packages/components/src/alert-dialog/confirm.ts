import './alert-dialog.css';

export interface ConfirmOptions {
  title: string;
  description?: string;
  /** Default "Confirm". */
  confirmLabel?: string;
  /** Default "Cancel". */
  cancelLabel?: string;
  /** Red confirm button, and the focus starts on Cancel. */
  destructive?: boolean;
}

let seq = 0;

function add(parent: HTMLElement, tag: string, className: string, text?: string): HTMLElement {
  const node = document.createElement(tag);
  node.className = className;
  if (text) node.textContent = text;
  parent.appendChild(node);
  return node;
}

/**
 * Asks with an alert dialog and resolves to true when the user confirms, false
 * when they cancel or press Escape. Looks like `<AlertDialog>` and needs no
 * component on the page. Client-only.
 */
export function confirm(options: ConfirmOptions | string): Promise<boolean> {
  if (typeof document === 'undefined') {
    throw new Error('confirm() is client-only: call it from an event handler or onMount, not during server rendering');
  }
  const opts: ConfirmOptions = typeof options === 'string' ? { title: options } : options;
  const opener = document.activeElement as HTMLElement | null;
  // Inside an open Dialog or Sheet the question belongs to it, so that asking
  // does not count as a click outside, which would close it.
  const host = (opener && (opener.closest('[aria-modal="true"]') as HTMLElement | null)) || document.body;
  const root = document.documentElement;
  const overflow = root.style.overflow;
  const id = 'krate-confirm-' + ++seq;

  const dialog = add(host, 'dialog', 'krate-alert-dialog-content') as HTMLDialogElement;
  dialog.setAttribute('role', 'alertdialog');
  dialog.setAttribute('aria-labelledby', id);
  add(dialog, 'h2', 'krate-alert-dialog-title', opts.title).id = id;
  if (opts.description) {
    add(dialog, 'p', 'krate-alert-dialog-description', opts.description).id = id + '-text';
    dialog.setAttribute('aria-describedby', id + '-text');
  }
  const actions = add(dialog, 'div', 'krate-confirm-actions');
  const cancel = add(actions, 'button', 'krate-alert-dialog-cancel', opts.cancelLabel || 'Cancel') as HTMLButtonElement;
  const ok = add(actions, 'button', 'krate-alert-dialog-action', opts.confirmLabel || 'Confirm') as HTMLButtonElement;
  cancel.type = ok.type = 'button';
  if (opts.destructive) ok.setAttribute('data-destructive', '');

  return new Promise((resolve) => {
    let answer = false;
    const close = () => dialog.close();
    ok.addEventListener('click', () => {
      answer = true;
      close();
    });
    cancel.addEventListener('click', close);
    // The browser traps Tab and closes on Escape; the keyboard script of an
    // overlay around the question must not act on the same keys.
    dialog.addEventListener('keydown', (e) => e.stopPropagation());
    window.addEventListener('popstate', close);
    dialog.addEventListener('close', () => {
      window.removeEventListener('popstate', close);
      dialog.remove();
      root.style.overflow = overflow;
      if (opener && opener.isConnected) opener.focus();
      resolve(answer);
    });
    root.style.overflow = 'hidden';
    dialog.showModal();
    (opts.destructive ? cancel : ok).focus();
  });
}
