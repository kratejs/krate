import '../button/button.css';
import { createSignal, onCleanup, onMount, subscribeNavigation } from '@krate/runtime';
import type { NativeDivProps } from '../native';
import { SidebarCtx } from './sidebar-context';

/** Other attributes and events go on the element around the two buttons. */
export interface SidebarTriggerProps extends NativeDivProps {
  /** Accessible name. Default "Toggle sidebar". */
  label?: string;
  /** Icon to use instead of the default one. */
  icon?: any;
}

function PanelIcon() {
  return (
    <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
      <path d="M4 5h16v14H4zM10 5v14" />
    </svg>
  );
}

/**
 * Opens and closes the sidebar, also with Ctrl+B or Cmd+B. CSS shows one of two
 * buttons: the drawer's, which needs no JavaScript, or the wide screen's.
 */
export function SidebarTrigger(props: SidebarTriggerProps) {
  const { label, icon, class: cls, className, ...rest } = props;
  const { id, storageKey } = SidebarCtx.use();
  const name = label || 'Toggle sidebar';
  const [open, setOpen] = createSignal(true);

  function toggle() {
    const next = !open();
    setOpen(next);
    const state = next ? 'open' : 'closed';
    document.documentElement.setAttribute('data-krate-sidebar', state);
    try {
      localStorage.setItem(storageKey, state);
    } catch {
      // Storage can be blocked; the state then lasts for the visit.
    }
  }

  onMount(() => {
    setOpen(document.documentElement.getAttribute('data-krate-sidebar') !== 'closed');
    const wide = matchMedia('(min-width: 768px)');
    const drawer = () => document.getElementById(id);
    const hide = () => {
      const el = drawer();
      if (el && el.matches(':popover-open')) el.hidePopover();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() !== 'b' || !(e.ctrlKey || e.metaKey) || e.altKey || e.shiftKey || e.defaultPrevented) return;
      // In rich text the keys make text bold.
      if ((e.target as HTMLElement).isContentEditable) return;
      e.preventDefault();
      if (wide.matches) toggle();
      else drawer()?.togglePopover();
    };
    document.addEventListener('keydown', onKey);
    wide.addEventListener('change', hide);
    const unsubscribe = subscribeNavigation(hide);
    onCleanup(() => {
      document.removeEventListener('keydown', onKey);
      wide.removeEventListener('change', hide);
      unsubscribe();
    });
  });

  return (
    <span {...rest} class={"krate-sidebar-trigger" + (cls ? " " + cls : "") + (className ? " " + className : "")}>
      <button class="krate-button krate-button-ghost krate-button-icon krate-sidebar-open" type="button" popovertarget={id} aria-label={name}>
        {icon || <PanelIcon />}
      </button>
      <button class="krate-button krate-button-ghost krate-button-icon krate-sidebar-collapse" type="button" aria-controls={id} aria-expanded={open() ? "true" : "false"} aria-label={name} onClick={toggle}>
        {icon || <PanelIcon />}
      </button>
    </span>
  );
}
