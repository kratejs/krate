import { onCleanup } from '@krate/runtime';

export function useHoverDismiss() {
  let hovered: HTMLElement | null = null;
  function dismiss(event: KeyboardEvent) {
    if (event.key === 'Escape' && hovered) hovered.dataset.dismissed = 'true';
  }
  function detach() {
    hovered?.ownerDocument.removeEventListener('keydown', dismiss);
    hovered = null;
  }
  onCleanup(detach);
  function onEnter(event: Event) {
    detach();
    hovered = event.currentTarget as HTMLElement;
    delete hovered.dataset.dismissed;
    hovered.ownerDocument.addEventListener('keydown', dismiss);
  }
  function onLeave(event: Event) {
    detach();
    const root = event.currentTarget as HTMLElement;
    if (!root.matches(':focus-within')) delete root.dataset.dismissed;
  }
  function onKeyDown(event: KeyboardEvent) {
    if (event.key === 'Escape') (event.currentTarget as HTMLElement).dataset.dismissed = 'true';
  }
  function onBlur(event: FocusEvent) {
    const root = event.currentTarget as HTMLElement;
    if (!hovered && !root.contains(event.relatedTarget as Node | null)) delete root.dataset.dismissed;
  }
  return { onEnter, onLeave, onKeyDown, onBlur };
}
