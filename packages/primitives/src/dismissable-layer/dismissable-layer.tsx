import { onCleanup, onMount, Slot } from '@krate/runtime';
import { composeRefs, type PartProps } from '../foundation/core';

export interface DismissableLayerProps extends PartProps {
  children?: any;
  class?: string;
  disableOutsidePointerEvents?: boolean;
  onDismiss: () => void;
  onEscapeKeyDown?: (event: KeyboardEvent) => void;
  onPointerDownOutside?: (event: PointerEvent) => void;
  onFocusOutside?: (event: FocusEvent) => void;
  onInteractOutside?: (event: PointerEvent | FocusEvent) => void;
}

interface Layer {
  element: HTMLElement;
  props: DismissableLayerProps;
}

const stacks = new WeakMap<Document, Layer[]>();
const branchSets = new WeakMap<Document, Set<HTMLElement>>();

/** Mark an external subtree as belonging to active dismissable layers. */
export function registerBranch(element: HTMLElement) {
  const doc = element.ownerDocument;
  let set = branchSets.get(doc);
  if (!set) {
    set = new Set();
    branchSets.set(doc, set);
  }
  set.add(element);
  return () => {
    set?.delete(element);
    if (set && set.size === 0) branchSets.delete(doc);
  };
}

function isInBranch(doc: Document, path: EventTarget[]) {
  const branches = branchSets.get(doc);
  if (!branches || !branches.size) return false;
  for (const branch of branches) {
    if (path.includes(branch)) return true;
  }
  return false;
}

/** One document listener per event prevents a single Escape from closing two layers. */
export function registerLayer(element: HTMLElement, props: DismissableLayerProps) {
  const doc = element.ownerDocument;
  let stack = stacks.get(doc);
  if (!stack) {
    stack = [];
    stacks.set(doc, stack);
    doc.addEventListener('keydown', escapeLayer);
    doc.addEventListener('pointerdown', outsideLayer);
    doc.addEventListener('focusin', outsideLayer);
  }
  const layer = { element, props };
  // Children may mount before their parent.
  const child = stack.findIndex((entry) => element.contains(entry.element));
  stack.splice(child === -1 ? stack.length : child, 0, layer);
  let originalPointerEvents: string | undefined;
  if (props.disableOutsidePointerEvents && doc.body) {
    originalPointerEvents = doc.body.style.pointerEvents;
    doc.body.style.pointerEvents = 'none';
    element.style.pointerEvents = 'auto';
  }
  return () => {
    if (props.disableOutsidePointerEvents && doc.body && originalPointerEvents !== undefined) {
      doc.body.style.pointerEvents = originalPointerEvents;
    }
    const index = stack.indexOf(layer);
    if (index === -1) return;
    stack.splice(index, 1);
    if (!stack.length) {
      stacks.delete(doc);
      doc.removeEventListener('keydown', escapeLayer);
      doc.removeEventListener('pointerdown', outsideLayer);
      doc.removeEventListener('focusin', outsideLayer);
    }
  };
}

function topLayer(event: Event) {
  const stack = stacks.get(event.currentTarget as Document);
  const layer = stack && stack[stack.length - 1];
  if (!layer || layer.element.closest('[inert]')) return;
  // Escape belongs to the native modal when it covers this layer.
  const modal = (event.target as Element | null)?.closest?.('dialog[open]');
  if (modal && !modal.contains(layer.element)) return;
  return layer;
}

function escapeLayer(event: KeyboardEvent) {
  if (event.key !== 'Escape' || event.isComposing || event.defaultPrevented) return;
  const layer = topLayer(event);
  if (!layer) return;
  layer.props.onEscapeKeyDown?.(event);
  if (!event.defaultPrevented) {
    event.preventDefault();
    layer.props.onDismiss();
  }
}

function outsideLayer(event: PointerEvent | FocusEvent) {
  const doc = event.currentTarget as Document;
  const layer = topLayer(event);
  if (!layer || event.defaultPrevented) return;
  const path = event.composedPath();
  if (path.includes(layer.element) || isInBranch(doc, path)) return;
  if (event.type === 'pointerdown') layer.props.onPointerDownOutside?.(event as PointerEvent);
  else layer.props.onFocusOutside?.(event as FocusEvent);
  layer.props.onInteractOutside?.(event);
  if (!event.defaultPrevented) layer.props.onDismiss();
}

export function DismissableLayer(props: DismissableLayerProps) {
  const {
    disableOutsidePointerEvents,
    onDismiss,
    onEscapeKeyDown,
    onPointerDownOutside,
    onFocusOutside,
    onInteractOutside,
    ref,
    children,
    asChild,
    ...rest
  } = props;
  let element: HTMLElement | null = null;
  onMount(() => {
    if (element) {
      onCleanup(
        registerLayer(element, {
          disableOutsidePointerEvents,
          onDismiss,
          onEscapeKeyDown,
          onPointerDownOutside,
          onFocusOutside,
          onInteractOutside,
        }),
      );
    }
  });
  const attach = composeRefs(ref, (node: Element | null) => {
    element = node as HTMLElement | null;
  });
  if (asChild) return <Slot {...rest} ref={attach}>{children}</Slot>;
  return <div {...rest} ref={attach}>{children}</div>;
}

export function DismissableLayerBranch(props: PartProps) {
  const { ref, children, asChild, ...rest } = props;
  let element: HTMLElement | null = null;
  onMount(() => {
    if (element) onCleanup(registerBranch(element));
  });
  const attach = composeRefs(ref, (node: Element | null) => {
    element = node as HTMLElement | null;
  });
  if (asChild) return <Slot {...rest} ref={attach}>{children}</Slot>;
  return <div {...rest} ref={attach}>{children}</div>;
}

DismissableLayer.Root = DismissableLayer;
DismissableLayer.Branch = DismissableLayerBranch;
