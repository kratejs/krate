import { createEffect, createSignal, onCleanup, onMount } from '@krate/runtime';
import { useId } from 'react';
import { Command, type CommandItem, type CommandSource } from './command';

export interface CommandDialogProps {
  items: CommandItem[];
  source?: CommandSource;
  /** Runs with the item's value, for link items too, after the palette closed. */
  onSelect?: (value: string) => void;
  placeholder?: string;
  emptyText?: string;
  /** Accessible name. Default "Command palette". */
  label?: string;
  /** The key that opens it together with Ctrl or Cmd; "" for none. Default "k". */
  shortcut?: string;
  /** Controlled state. */
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  /** Content of a button that opens the palette. Without it only the shortcut and `open` do. */
  children?: any;
  /** Extra classes for the button. */
  class?: string;
  /** Alias of `class`. */
  className?: string;
  /** Id of the `<dialog>` element, whose `showModal()` opens it from code. */
  id?: string;
}

/**
 * Command palette: a `Command` in a modal, opened with Ctrl+K or Cmd+K. Uses the
 * native `<dialog>`, which keeps the focus inside and gives it back.
 */
export function CommandDialog(props: CommandDialogProps) {
  const { items, onSelect, placeholder, emptyText, label, shortcut, onOpenChange, children, class: cls, className, id } = props;
  const generatedId = useId();
  const dialogId = id || generatedId;
  const name = label || 'Command palette';
  const key = shortcut === undefined ? 'k' : shortcut.toLowerCase();
  const [open, setOpen] = createSignal(false);
  const [mac, setMac] = createSignal(false);
  let dialog: HTMLDialogElement | null = null;

  function show() {
    if (props.open === false) { onOpenChange?.(true); return; }
    if (dialog && !dialog.open) dialog.showModal();
  }

  function hide() {
    if (props.open === true) { onOpenChange?.(false); return; }
    if (dialog && dialog.open) dialog.close();
  }

  // The list exists only while the palette is open, so it starts afresh.
  function changed(next: boolean) {
    if (next === open()) return;
    setOpen(next);
    if (next) {
      requestAnimationFrame(() => {
        const input = dialog && (dialog.querySelector('input') as HTMLElement | null);
        if (input) input.focus();
      });
    }
    if (props.open === undefined && onOpenChange) onOpenChange(next);
  }

  function chosen(value: string) {
    hide();
    if (onSelect) onSelect(value);
  }

  createEffect(() => {
    const wanted = props.open;
    if (wanted !== undefined) queueMicrotask(wanted ? show : hide);
  });

  onMount(() => {
    setMac(/Mac|iP(hone|ad|od)/.test(navigator.platform));
    const onKey = (e: KeyboardEvent) => {
      if (e.isComposing || !key || e.key.toLowerCase() !== key || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.defaultPrevented) return;
      // Another modal is open.
      if (!dialog || dialog.closest('[inert]')) return;
      e.preventDefault();
      if (dialog.open) hide();
      else show();
    };
    // showModal() from code has no event in every browser, so watch the attribute.
    const watch = new MutationObserver(() => changed(!!dialog && dialog.open));
    if (dialog) watch.observe(dialog, { attributes: true, attributeFilter: ['open'] });
    const cancel = (event: Event) => {
      if (props.open === undefined) return;
      event.preventDefault();
      hide();
    };
    dialog?.addEventListener('cancel', cancel);
    document.addEventListener('keydown', onKey);
    onCleanup(() => {
      dialog?.removeEventListener('cancel', cancel);
      watch.disconnect();
      document.removeEventListener('keydown', onKey);
    });
  });

  return (
    <>
      {children ? (
        <button class={"krate-command-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")} type="button" aria-haspopup="dialog" aria-keyshortcuts={key ? "Control+" + key.toUpperCase() + " Meta+" + key.toUpperCase() : undefined} onClick={show}>
          <span>{children}</span>
          {key ? <kbd class="krate-command-key" aria-hidden="true">{mac() ? "⌘" : "Ctrl "}{key.toUpperCase()}</kbd> : null}
        </button>
      ) : null}
      <dialog
        id={dialogId}
        class="krate-command-dialog"
        aria-label={name}
        ref={(el: Element) => { dialog = el as HTMLDialogElement; }}
        onClick={(e: any) => { if (e.target === dialog) hide(); }}
      >
        {open() ? <Command source={props.source} items={items} placeholder={placeholder} emptyText={emptyText} label={name} grouped autoFocus onSelect={chosen} /> : null}
      </dialog>
    </>
  );
}
