import { onMount, onCleanup } from '@krate/runtime';
import { Primitive, type PartProps } from '../foundation/core';
import { positionOverlay, type PositionOptions } from './position';

export interface OverlayOptions extends PositionOptions {
  forceMount?: boolean;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onPointerDownOutside?: (event: PointerEvent) => void;
  onInteractOutside?: (event: Event) => void;
  onOpenAutoFocus?: (event: Event) => void;
  onCloseAutoFocus?: (event: Event) => void;
}

export function OverlayArrow(props: PartProps) {
  return <Primitive {...props} aria-hidden="true" data-krate-arrow="" />;
}

export function OverlayAnchor(props: PartProps) {
  return <Primitive {...props} data-krate-anchor="" />;
}

export function scopeOf(el: Element) {
  const closest = el.closest<HTMLElement & { _krateScope?: HTMLElement }>('[data-kz],[data-kportal]');
  return closest?._krateScope || closest;
}

export function OverlayPortal(props: { children?: any; container?: HTMLElement; forceMount?: boolean }) {
  let host: HTMLElement & { _krateScope?: HTMLElement };
  onMount(() => {
    const owner = host.parentElement?.closest<HTMLElement>('[data-kz]');
    if (!owner) return;
    host._krateScope = owner;
    host.dir = getComputedStyle(owner).direction === 'rtl' ? 'rtl' : 'ltr';
    const marker = document.createComment('portal');
    host.before(marker);
    // Keep compiler-generated controller inputs in the original CSS scope.
    for (const input of host.querySelectorAll('input.krc-h')) {
      if (input.closest('[data-kz]') === owner) marker.before(input);
    }
    (props.container || document.body).append(host);
    function sync() {
      const checked = Array.from(owner!.querySelectorAll<HTMLInputElement>('input.krc-h:checked')).find(el => el.closest('[data-kz]') === owner);
      const open = !!checked && checked.dataset.ka !== 'x';
      host.hidden = !open && !props.forceMount;
      host.dataset.state = open ? 'open' : 'closed';
      host.inert = !open;
      for (const panel of host.querySelectorAll<HTMLElement>('[data-ka=p]')) {
        if (scopeOf(panel) !== owner) continue;
        const trigger = Array.from(owner!.querySelectorAll<HTMLElement>('[data-ka=t]')).find(el => el.getAttribute('aria-controls') === panel.id);
        const active = open && (!trigger || (trigger.getAttribute('for') || trigger.dataset.kfor) === checked?.id);
        if (panel.parentElement) panel.parentElement.hidden = !active && !props.forceMount;
        panel.dataset.state = active ? 'open' : 'closed';
      }
    }
    sync();
    owner.addEventListener('kratesync', sync);
    onCleanup(() => {
      owner.removeEventListener('kratesync', sync);
      if (marker.parentNode) marker.replaceWith(host);
      else host.remove();
    });
  });
  return <div data-kportal="" hidden ref={(el: Element) => { host = el as HTMLElement; }}>{props.children}</div>;
}

export function OverlayBackdrop(props: PartProps & { forceMount?: boolean }) {
  const { forceMount, ...rest } = props;
  let el: HTMLElement;
  onMount(() => {
    const owner = scopeOf(el);
    if (!owner) return;
    function sync() {
      const open = !owner!.querySelector<HTMLInputElement>('input[data-ka=x]')?.checked;
      el.hidden = !open && !forceMount;
      el.dataset.state = open ? 'open' : 'closed';
    }
    sync();
    owner.addEventListener('kratesync', sync);
    onCleanup(() => owner.removeEventListener('kratesync', sync));
  });
  return <Primitive {...rest} aria-hidden="true" ref={(node: Element) => { el = node as HTMLElement; }} />;
}

export function overlayRef(options: OverlayOptions, kind: string) {
  return (node: Element) => {
    if (!node) return;
    const el = node as HTMLElement;
    let stop: (() => void) | undefined;
    function sync() {
      stop?.();
      stop = undefined;
      if (el.dataset.state !== 'open' || kind === 'dialog' || kind === 'alert-dialog') return;
      const owner = scopeOf(el);
      const anchor = owner?.querySelector<HTMLElement>('[data-krate-anchor]') ||
        Array.from(owner?.querySelectorAll<HTMLElement>('[aria-controls]') || []).find(n => n.getAttribute('aria-controls') === el.id && n.getClientRects().length);
      if (anchor) {
        el.dataset.floating = kind;
        stop = positionOverlay(anchor, el, undefined, options);
      }
    }
    const events: Record<string, (event: any) => void> = {
      krateescape: event => options.onEscapeKeyDown?.(event),
      krateoutside: event => { options.onPointerDownOutside?.(event); options.onInteractOutside?.(event); },
      krateopenfocus: event => options.onOpenAutoFocus?.(event),
      krateclosefocus: event => options.onCloseAutoFocus?.(event),
    };
    for (const name in events) el.addEventListener(name, events[name]);
    const observer = new MutationObserver(sync);
    observer.observe(el, { attributes: true, attributeFilter: ['data-state'] });
    queueMicrotask(sync);
    return () => {
      observer.disconnect();
      stop?.();
      for (const name in events) el.removeEventListener(name, events[name]);
    };
  };
}
