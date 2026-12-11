// Gesture helpers: hover() and press() filter touch-emulated and secondary
// pointers and interoperate with drag; inView() wraps IntersectionObserver.
// Ported from motion-dom and framer-motion (MIT, Copyright (c) 2018 Framer
// B.V.), see NOTICE.

export type ElementOrSelector = Element | Element[] | NodeListOf<Element> | string;

export interface EventInfo {
  point: { x: number; y: number };
}

export const isDragging = { x: false, y: false };
export const isDragActive = (): boolean => isDragging.x || isDragging.y;

/** Claims the drag lock for an axis (or both); returns the release, or null when taken. */
export function setDragLock(axis: boolean | 'x' | 'y' | 'lockDirection' | undefined): (() => void) | null {
  if (axis === 'x' || axis === 'y') {
    if (isDragging[axis]) return null;
    isDragging[axis] = true;
    return () => {
      isDragging[axis] = false;
    };
  }
  if (isDragging.x || isDragging.y) return null;
  isDragging.x = isDragging.y = true;
  return () => {
    isDragging.x = isDragging.y = false;
  };
}

export function resolveElements(target: ElementOrSelector | EventTarget, scope?: { current: Element | null }, cache?: Record<string, NodeListOf<Element>>): Element[] {
  if ((typeof EventTarget !== 'undefined' && target instanceof EventTarget) || typeof (target as EventTarget).addEventListener === 'function') return [target as Element];
  if (typeof target === 'string') {
    const root: ParentNode = scope && scope.current ? scope.current : document;
    const els = cache?.[target] ?? root.querySelectorAll(target);
    return els ? Array.from(els) : [];
  }
  return Array.from(target as ArrayLike<Element>);
}

export const isPrimaryPointer = (e: PointerEvent | MouseEvent): boolean => {
  if ((e as PointerEvent).pointerType === 'mouse') return typeof e.button !== 'number' || e.button <= 0;
  return (e as PointerEvent).isPrimary !== false;
};

export function extractEventInfo(e: PointerEvent | MouseEvent): EventInfo {
  // Page coordinates; environments without pageX (DOM emulations) derive them.
  const sx = typeof window !== 'undefined' ? window.scrollX || 0 : 0;
  const sy = typeof window !== 'undefined' ? window.scrollY || 0 : 0;
  const x = e.pageX || (e.clientX ? e.clientX + sx : 0);
  const y = e.pageY || (e.clientY ? e.clientY + sy : 0);
  return { point: { x, y } };
}

export function addDomEvent(target: EventTarget, name: string, handler: EventListener, options: AddEventListenerOptions = { passive: true }): () => void {
  target.addEventListener(name, handler, options);
  return () => target.removeEventListener(name, handler);
}

export function addPointerEvent(target: EventTarget, name: string, handler: (e: PointerEvent, info: EventInfo) => void, options?: AddEventListenerOptions): () => void {
  return addDomEvent(target, name, ((e: PointerEvent) => isPrimaryPointer(e) && handler(e, extractEventInfo(e))) as EventListener, options);
}

function setupGesture(target: ElementOrSelector, options: AddEventListenerOptions): [Element[], AddEventListenerOptions, () => void] {
  const elements = resolveElements(target);
  const ctrl = new AbortController();
  return [elements, { passive: true, ...options, signal: ctrl.signal }, () => ctrl.abort()];
}

/** Calls onHoverStart when a (non-touch) pointer enters; the function it returns runs on leave. */
export function hover(
  target: ElementOrSelector,
  onHoverStart: (el: Element, e: PointerEvent) => void | ((e: PointerEvent) => void),
  options: AddEventListenerOptions = {},
): () => void {
  const [elements, eventOptions, cancel] = setupGesture(target, options);
  const valid = (e: PointerEvent): boolean => !(e.pointerType === 'touch' || isDragActive());
  const onEnter = (enter: Event): void => {
    const e = enter as PointerEvent;
    if (!valid(e)) return;
    const el = e.currentTarget as Element;
    const onEnd = onHoverStart(el, e);
    if (typeof onEnd !== 'function' || !el) return;
    const onLeave = (leave: Event): void => {
      if (!valid(leave as PointerEvent)) return;
      onEnd(leave as PointerEvent);
      el.removeEventListener('pointerleave', onLeave);
    };
    el.addEventListener('pointerleave', onLeave, eventOptions);
  };
  for (const el of elements) el.addEventListener('pointerenter', onEnter, eventOptions);
  return cancel;
}

const isPressing = new WeakSet<EventTarget>();
const keyboardFocusable = new Set(['BUTTON', 'INPUT', 'SELECT', 'TEXTAREA', 'A']);

const isNodeOrChild = (parent: Element, child: Element | null): boolean => {
  for (let n: Element | null = child; n; n = n.parentElement) if (n === parent) return true;
  return false;
};

function firePointerEvent(target: Element, type: string): void {
  const Ctor: typeof PointerEvent = typeof PointerEvent !== 'undefined' ? PointerEvent : (MouseEvent as any);
  target.dispatchEvent(new Ctor('pointer' + type, { isPrimary: true, bubbles: true } as PointerEventInit));
}

function enableKeyboardPress(focus: Event, options: AddEventListenerOptions): void {
  const el = focus.currentTarget as Element | null;
  if (!el) return;
  const onKeyDown = (e: Event): void => {
    if ((e as KeyboardEvent).key !== 'Enter' || isPressing.has(el)) return;
    firePointerEvent(el, 'down');
    const onKeyUp = (u: Event): void => {
      if ((u as KeyboardEvent).key === 'Enter') firePointerEvent(el, 'up');
    };
    el.addEventListener('keyup', onKeyUp, options);
    el.addEventListener('blur', () => firePointerEvent(el, 'cancel'), options);
  };
  el.addEventListener('keydown', onKeyDown, options);
  el.addEventListener('blur', () => el.removeEventListener('keydown', onKeyDown), options);
}

export interface PressOptions extends AddEventListenerOptions {
  useGlobalTarget?: boolean;
}

/**
 * Calls onPressStart on a primary pointer down (or Enter on a focused
 * element); the function it returns runs on release with `success` when the
 * pointer was released over the element.
 */
export function press(
  target: ElementOrSelector,
  onPressStart: (el: Element, e: PointerEvent) => void | ((e: PointerEvent, info: { success: boolean }) => void),
  options: PressOptions = {},
): () => void {
  const [targets, eventOptions, cancel] = setupGesture(target, options);
  const valid = (e: PointerEvent): boolean => isPrimaryPointer(e) && !isDragActive();
  const start = (startEvent: Event): void => {
    const e = startEvent as PointerEvent;
    const el = e.currentTarget as Element;
    if (!valid(e)) return;
    isPressing.add(el);
    const onEnd = onPressStart(el, e);
    const end = (endEvent: PointerEvent, success: boolean): void => {
      window.removeEventListener('pointerup', onUp);
      window.removeEventListener('pointercancel', onCancel);
      isPressing.delete(el);
      if (!valid(endEvent)) return;
      if (typeof onEnd === 'function') onEnd(endEvent, { success });
    };
    const onUp = (up: Event): void =>
      end(up as PointerEvent, (el as unknown) === window || (el as unknown) === document || !!options.useGlobalTarget || isNodeOrChild(el, up.target as Element));
    const onCancel = (c: Event): void => end(c as PointerEvent, false);
    window.addEventListener('pointerup', onUp, eventOptions);
    window.addEventListener('pointercancel', onCancel, eventOptions);
  };
  for (const t of targets) {
    const downTarget: EventTarget = options.useGlobalTarget ? window : t;
    downTarget.addEventListener('pointerdown', start, eventOptions);
    if (t instanceof HTMLElement) {
      t.addEventListener('focus', (e) => enableKeyboardPress(e, eventOptions), eventOptions);
      if (!keyboardFocusable.has(t.tagName) && t.tabIndex === -1 && !t.hasAttribute('tabindex')) t.tabIndex = 0;
    }
  }
  return cancel;
}

export interface InViewOptions {
  root?: Element | Document;
  margin?: string;
  amount?: 'some' | 'all' | number;
}

const thresholds = { some: 0, all: 1 };

/** Calls onStart when an element enters the viewport; the function it returns runs when it leaves. */
export function inView(
  target: ElementOrSelector,
  onStart: (el: Element, entry: IntersectionObserverEntry) => void | ((entry: IntersectionObserverEntry) => void),
  { root, margin: rootMargin, amount = 'some' }: InViewOptions = {},
): () => void {
  const elements = resolveElements(target);
  const active = new WeakMap<Element, (entry: IntersectionObserverEntry) => void>();
  const observer = new IntersectionObserver(
    (entries) => {
      for (const entry of entries) {
        const onEnd = active.get(entry.target);
        if (entry.isIntersecting === Boolean(onEnd)) continue;
        if (entry.isIntersecting) {
          const next = onStart(entry.target, entry);
          if (typeof next === 'function') active.set(entry.target, next);
          else observer.unobserve(entry.target);
        } else if (typeof onEnd === 'function') {
          onEnd(entry);
          active.delete(entry.target);
        }
      }
    },
    { root: root as Element | Document | null | undefined, rootMargin, threshold: typeof amount === 'number' ? amount : thresholds[amount] },
  );
  for (const el of elements) observer.observe(el);
  return () => observer.disconnect();
}

const observerCallbacks = new WeakMap<Element, (entry: IntersectionObserverEntry) => void>();
const observers = new WeakMap<Element | Document, Record<string, IntersectionObserver>>();

/** One shared IntersectionObserver per root and options for whileInView. */
export function observeIntersection(el: Element, options: IntersectionObserverInit, cb: (entry: IntersectionObserverEntry) => void): () => void {
  const lookup = (options.root as Element | Document) || document;
  let byKey = observers.get(lookup);
  if (!byKey) observers.set(lookup, (byKey = {}));
  const { root: _r, ...rest } = options;
  const key = JSON.stringify(rest);
  if (!byKey[key]) {
    byKey[key] = new IntersectionObserver((entries) => {
      for (const entry of entries) observerCallbacks.get(entry.target)?.(entry);
    }, options);
  }
  const observer = byKey[key];
  observerCallbacks.set(el, cb);
  observer.observe(el);
  return () => {
    observerCallbacks.delete(el);
    observer.unobserve(el);
  };
}
