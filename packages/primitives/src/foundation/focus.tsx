import { onCleanup, onMount } from '@krate/runtime';
import { collection, composeRefs, Primitive, type PartProps } from './core';

export interface FocusOptions {
  trapped?: boolean;
  loop?: boolean;
  branches?: HTMLElement[];
  onMountAutoFocus?: (event: Event) => void;
  onUnmountAutoFocus?: (event: Event) => void;
}

const guardCounts = new WeakMap<Document, number>();

function createFocusGuard(doc: Document) {
  const el = doc.createElement('span');
  el.setAttribute('data-krate-focus-guard', '');
  el.tabIndex = 0;
  el.style.cssText = 'outline:none;opacity:0;position:fixed;pointer-events:none';
  return el;
}

/** Add invisible focusable guards at document edges so Tab stays inside modal scopes. */
export function useFocusGuards(enabled = true, ownerDocument?: Document) {
  onMount(() => {
    if (!enabled) return;
    const doc = ownerDocument || (typeof document !== 'undefined' ? document : undefined);
    if (!doc?.body) return;
    const count = (guardCounts.get(doc) || 0) + 1;
    guardCounts.set(doc, count);
    if (count === 1) {
      const edges = doc.querySelectorAll('[data-krate-focus-guard]');
      doc.body.insertAdjacentElement('afterbegin', edges[0] || createFocusGuard(doc));
      doc.body.insertAdjacentElement('beforeend', edges[1] || createFocusGuard(doc));
    }
    onCleanup(() => {
      const next = Math.max(0, (guardCounts.get(doc) || 1) - 1);
      guardCounts.set(doc, next);
      if (next === 0) {
        doc.querySelectorAll('[data-krate-focus-guard]').forEach((node) => node.remove());
      }
    });
  });
}

export function FocusGuards(props: { children?: any }) {
  useFocusGuards();
  return <>{props.children}</>;
}

const scopes = new WeakMap<Document, HTMLElement[]>();
export function focusScope(root: HTMLElement, options: FocusOptions = {}) {
  const doc = root.ownerDocument;
  const previous = doc.activeElement as HTMLElement | null;
  const stack = scopes.get(doc) || [];
  scopes.set(doc, stack);
  stack.push(root);
  let last: HTMLElement | null = null;
  const items = () =>
    collection(root, 'a[href],button,input:not([type=hidden]),textarea,select,[tabindex]').filter(
      (el) => el.tabIndex >= 0 && !el.hasAttribute('data-krate-focus-guard'),
    );
  const active = () => stack[stack.length - 1] === root;
  function key(e: KeyboardEvent) {
    if (!active() || e.key !== 'Tab' || e.defaultPrevented || !(options.trapped || options.loop)) return;
    const list = items();
    const first = list[0];
    const end = list[list.length - 1];
    if (!first || doc.activeElement === root || doc.activeElement === (e.shiftKey ? first : end)) {
      e.preventDefault();
      if (options.loop || doc.activeElement === root) (e.shiftKey ? end : first)?.focus();
    }
  }
  function focus(e: FocusEvent) {
    if (!active()) return;
    const target = e.target as HTMLElement;
    if (root.contains(target)) last = target;
    else if (options.trapped && !options.branches?.some((b) => b.contains(target))) {
      (last && root.contains(last) ? last : items()[0] || root).focus();
    }
  }
  doc.addEventListener('focusin', focus);
  root.addEventListener('keydown', key);
  const event = new Event('mountAutoFocus', { cancelable: true });
  options.onMountAutoFocus?.(event);
  if (!event.defaultPrevented && !root.contains(previous)) (items()[0] || root).focus();
  return () => {
    const restore = active();
    const idx = stack.indexOf(root);
    if (idx !== -1) stack.splice(idx, 1);
    doc.removeEventListener('focusin', focus);
    root.removeEventListener('keydown', key);
    const exit = new Event('unmountAutoFocus', { cancelable: true });
    options.onUnmountAutoFocus?.(exit);
    if (restore && !exit.defaultPrevented && previous?.isConnected) previous.focus();
  };
}

export function FocusScope(props: PartProps & FocusOptions) {
  const { trapped, loop, branches, onMountAutoFocus, onUnmountAutoFocus, ref, children, ...rest } = props;
  let el: HTMLElement;
  useFocusGuards(Boolean(trapped));
  onMount(() =>
    onCleanup(
      focusScope(el, { trapped, loop, branches, onMountAutoFocus, onUnmountAutoFocus }),
    ),
  );
  return (
    <Primitive
      {...rest}
      tabIndex={-1}
      ref={composeRefs(ref, (node: Element | null) => {
        if (node) el = node as HTMLElement;
      })}
    >
      {children}
    </Primitive>
  );
}
FocusScope.Root = FocusScope;
