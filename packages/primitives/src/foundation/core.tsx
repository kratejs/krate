import { createContext, createEffect, createSignal, onCleanup, onMount, Slot } from '@krate/runtime';
import type { NativeDivProps } from '../native';

export interface PartProps extends NativeDivProps {
  asChild?: boolean;
  children?: any;
  [key: string]: any;
}
export type Orientation = 'horizontal' | 'vertical';
export type Direction = 'ltr' | 'rtl';

const PRIMITIVE_TAGS = [
  'a', 'aside', 'button', 'div', 'fieldset', 'footer', 'form',
  'h1', 'h2', 'h3', 'h4', 'h5', 'h6', 'header', 'img', 'input',
  'label', 'li', 'main', 'nav', 'ol', 'p', 'section', 'span', 'svg', 'ul',
] as const;

type PrimitiveTag = (typeof PRIMITIVE_TAGS)[number];
type PrimitiveComponent = (props: PartProps) => any;
type PrimitiveFactory = PrimitiveComponent & Record<PrimitiveTag, PrimitiveComponent>;

function createPrimitiveTag(tag: PrimitiveTag): PrimitiveComponent {
  return function PrimitiveTag(props: PartProps) {
    const { asChild, children, ...rest } = props;
    if (asChild) return <Slot {...rest}>{children}</Slot>;
    const Tag = tag as any;
    return <Tag {...rest}>{children}</Tag>;
  };
}

function PrimitiveBase(props: PartProps) {
  const { asChild, children, ...rest } = props;
  if (asChild) return <Slot {...rest}>{children}</Slot>;
  return <div {...rest}>{children}</div>;
}

export const Primitive: PrimitiveFactory = Object.assign(
  PrimitiveBase,
  Object.fromEntries(PRIMITIVE_TAGS.map((tag) => [tag, createPrimitiveTag(tag)])) as Record<PrimitiveTag, PrimitiveComponent>,
);

export function composeRefs<T = Element>(
  ...refs: Array<((node: any) => any) | { current: any } | T | null | undefined>
) {
  return (node: T | null) => {
    const cleanups = refs.map((ref) => {
      if (typeof ref === 'function') {
        const fn = ref as (n: T | null) => void | (() => void);
        return fn(node) || (() => fn(null));
      }
      if (ref && typeof ref === 'object' && 'current' in ref) {
        (ref as { current: T | null }).current = node;
        return () => {
          if ((ref as { current: T | null }).current === node) (ref as { current: T | null }).current = null;
        };
      }
      return () => {};
    });
    return () => cleanups.forEach((cleanup) => cleanup());
  };
}

export function createControllableState<T>(read: () => T | undefined, initial: T, change?: (next: T) => void) {
  const [local, write] = createSignal(initial);
  function get(): T {
    const current = read();
    return current === undefined ? local() : current;
  }
  function set(next: T) {
    if (Object.is(get(), next)) return;
    if (read() === undefined) write(() => next);
    change?.(next);
  }
  return [get, set] as const;
}

export function createContextScope<T>(defaultValue?: T) {
  const ctx = createContext<T | undefined>(defaultValue);
  const scopes = new Map<string, ReturnType<typeof createContext<T | undefined>>>();
  function getCtx(scope?: string) {
    if (!scope) return ctx;
    let scoped = scopes.get(scope);
    if (!scoped) {
      scoped = createContext<T | undefined>(defaultValue);
      scopes.set(scope, scoped);
    }
    return scoped;
  }
  function Provider(props: { value: T; scope?: string; children?: any }) {
    const Target = getCtx(props.scope);
    return <Target.Provider value={props.value}>{props.children}</Target.Provider>;
  }
  function use(scope?: string): T | undefined {
    return getCtx(scope).use();
  }
  return [Provider, use] as const;
}

export function useEscapeKeydown(
  onEscapeKeyDown?: (event: KeyboardEvent) => void,
  ownerDocument?: Document,
) {
  onMount(() => {
    const doc = ownerDocument || (typeof document !== 'undefined' ? document : undefined);
    if (!doc) return;
    function handleKeyDown(event: KeyboardEvent) {
      if (event.key === 'Escape' && !event.isComposing && !event.defaultPrevented) {
        onEscapeKeyDown?.(event);
      }
    }
    doc.addEventListener('keydown', handleKeyDown);
    onCleanup(() => doc.removeEventListener('keydown', handleKeyDown));
  });
}

export function observeSize(element: Element, listener: (size: DOMRectReadOnly) => void) {
  const update = () => listener(element.getBoundingClientRect());
  update();
  if (typeof ResizeObserver === 'undefined') return () => {};
  const observer = new ResizeObserver(update);
  observer.observe(element);
  return () => observer.disconnect();
}

export function collection(root: HTMLElement, selector: string, owner?: string) {
  return Array.from(root.querySelectorAll<HTMLElement>(selector)).filter(
    (item) =>
      (!owner || item.closest(owner) === root) &&
      !item.matches(':disabled,[disabled],[aria-disabled=true],[data-disabled]') &&
      !item.closest('[hidden],[inert]') &&
      item.getClientRects().length > 0,
  );
}

/** DOM-ordered registry for dynamic compound component children. */
export function createCollection<ItemData extends Record<string, unknown> = Record<string, unknown>>() {
  const entries = new Map<HTMLElement, ItemData>();
  function register(el: HTMLElement, data: ItemData) {
    entries.set(el, data);
    return () => {
      entries.delete(el);
    };
  }
  function getItems(root?: HTMLElement | null): Array<{ ref: HTMLElement } & ItemData> {
    const list: Array<{ ref: HTMLElement } & ItemData> = [];
    for (const [el, data] of entries) {
      if (!el.isConnected) continue;
      if (root && !root.contains(el)) continue;
      list.push({ ref: el, ...data });
    }
    list.sort((a, b) => {
      if (a.ref === b.ref) return 0;
      return a.ref.compareDocumentPosition(b.ref) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1;
    });
    return list;
  }
  return { register, getItems };
}

export function nextItem(
  items: HTMLElement[],
  from: HTMLElement,
  key: string,
  orientation?: Orientation,
  loop = true,
  dir?: Direction,
) {
  let index = items.indexOf(from);
  if (index === -1 && items.length) {
    if (key === 'Home') return items[0];
    if (key === 'End') return items[items.length - 1];
    return items[0];
  }
  const rtl = dir ? dir === 'rtl' : getComputedStyle(from).direction === 'rtl';
  if (key === 'Home') index = 0;
  else if (key === 'End') index = items.length - 1;
  else if (orientation !== 'horizontal' && key === 'ArrowDown') index++;
  else if (orientation !== 'horizontal' && key === 'ArrowUp') index--;
  else if (orientation !== 'vertical' && key === 'ArrowRight') index += rtl ? -1 : 1;
  else if (orientation !== 'vertical' && key === 'ArrowLeft') index += rtl ? 1 : -1;
  else return;
  if (!items.length) return;
  if (!loop && (index < 0 || index >= items.length)) return;
  return items[(index + items.length) % items.length];
}

export function createTypeahead() {
  let text = '';
  let last = 0;
  return (items: HTMLElement[], from: HTMLElement | null, event: KeyboardEvent) => {
    if (event.key.length !== 1 || event.ctrlKey || event.metaKey || event.altKey || event.isComposing) return;
    if (event.key === ' ' && !text) return;
    const now = Date.now();
    const key = event.key.toLocaleLowerCase();
    text = now - last > 700 || text === key ? key : text + key;
    last = now;
    const fromIdx = from ? items.indexOf(from) : -1;
    const start = Math.max(0, fromIdx + (text.length === 1 ? 1 : 0));
    const ordered = [...items.slice(start), ...items.slice(0, start)];
    return ordered.find((item) =>
      (item.dataset.textValue ?? item.textContent ?? '').trim().toLocaleLowerCase().startsWith(text),
    );
  };
}

export interface RovingFocusOptions {
  orientation?: Orientation;
  dir?: Direction;
  loop?: boolean;
  currentTabStopId?: () => string | null | undefined;
  defaultCurrentTabStopId?: string;
  onCurrentTabStopIdChange?: (tabStopId: string) => void;
  onEntryFocus?: (event: Event) => void;
}

export function rovingFocus(
  root: HTMLElement,
  selector: string,
  owner: string,
  orientation?: Orientation,
  loop = true,
  options?: RovingFocusOptions,
) {
  const items = () => collection(root, selector, owner);
  let current: HTMLElement | undefined;
  let lastId = options?.defaultCurrentTabStopId;
  function refresh() {
    const list = items();
    const controlledId = options?.currentTabStopId?.();
    const targetId = controlledId !== undefined ? controlledId : lastId;
    if (targetId) {
      const byId = list.find((item) => item.dataset.tabStopId === targetId || item.id === targetId);
      if (byId) current = byId;
    }
    if (!current || !list.includes(current)) {
      current = list.find((item) => item.matches('[aria-checked=true],[aria-pressed=true],[data-current]')) || list[0];
    }
    for (const el of list) el.tabIndex = el === current ? 0 : -1;
  }
  function focus(e: FocusEvent) {
    const target = e.target as HTMLElement;
    if (target === root) {
      const entryEvent = new Event('rovingFocusGroup.onEntryFocus', { cancelable: true });
      options?.onEntryFocus?.(entryEvent);
      if (!entryEvent.defaultPrevented) {
        refresh();
        current?.focus();
      }
      return;
    }
    if (items().includes(target)) {
      current = target;
      const id = target.dataset.tabStopId || target.id;
      if (id && id !== lastId) {
        lastId = id;
        options?.onCurrentTabStopIdChange?.(id);
      }
      refresh();
    }
  }
  function key(e: KeyboardEvent) {
    if (e.defaultPrevented || e.isComposing || e.ctrlKey || e.metaKey || e.altKey) return;
    const list = items();
    if (!list.includes(e.target as HTMLElement)) return;
    const next = nextItem(list, e.target as HTMLElement, e.key, orientation, loop, options?.dir);
    if (next) {
      e.preventDefault();
      next.focus();
    }
  }
  const observer = new MutationObserver(refresh);
  observer.observe(root, {
    subtree: true,
    childList: true,
    attributes: true,
    attributeFilter: ['disabled', 'hidden', 'aria-disabled', 'data-disabled'],
  });
  root.addEventListener('keydown', key);
  root.addEventListener('focusin', focus);
  refresh();
  return () => {
    observer.disconnect();
    root.removeEventListener('keydown', key);
    root.removeEventListener('focusin', focus);
  };
}

export interface RovingFocusGroupProps extends PartProps {
  orientation?: Orientation;
  dir?: Direction;
  loop?: boolean;
  currentTabStopId?: string | null;
  defaultCurrentTabStopId?: string;
  onCurrentTabStopIdChange?: (tabStopId: string) => void;
  onEntryFocus?: (event: Event) => void;
}

export function RovingFocusGroup(props: RovingFocusGroupProps) {
  const {
    orientation,
    dir,
    loop = true,
    currentTabStopId,
    defaultCurrentTabStopId,
    onCurrentTabStopIdChange,
    onEntryFocus,
    children,
    ref,
    ...rest
  } = props;
  let root: HTMLElement;
  onMount(() =>
    onCleanup(
      rovingFocus(root, '[data-roving-item]', '[data-roving-group]', orientation, loop, {
        orientation,
        dir,
        loop,
        currentTabStopId: () => currentTabStopId,
        defaultCurrentTabStopId,
        onCurrentTabStopIdChange,
        onEntryFocus,
      }),
    ),
  );
  return (
    <Primitive
      {...rest}
      dir={dir}
      data-roving-group=""
      data-orientation={orientation}
      ref={composeRefs(ref, (el: Element | null) => {
        if (el) root = el as HTMLElement;
      })}
    >
      {children}
    </Primitive>
  );
}

export function RovingFocusItem(props: PartProps & { tabStopId?: string; focusable?: boolean; active?: boolean }) {
  const { tabStopId, focusable = true, active, ...rest } = props;
  return (
    <Primitive
      {...rest}
      data-roving-item=""
      data-tab-stop-id={tabStopId}
      data-current={active ? '' : undefined}
      data-disabled={!focusable ? '' : undefined}
      tabIndex={focusable ? -1 : undefined}
    />
  );
}
RovingFocusGroup.Root = RovingFocusGroup;
RovingFocusGroup.Item = RovingFocusItem;

export function afterExit(el: HTMLElement, finish: () => void) {
  let cancelled = false;
  const frame = requestAnimationFrame(() => {
    if (cancelled) return;
    const reduced = typeof window !== 'undefined' && window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    const animations = reduced
      ? []
      : (el.getAnimations?.({ subtree: true }) || []).filter((a) => a.effect?.getTiming().iterations !== Infinity);
    if (!animations.length) {
      finish();
      return;
    }
    Promise.allSettled(animations.map((a) => a.finished)).then(() => {
      if (!cancelled) finish();
    });
  });
  return () => {
    cancelled = true;
    cancelAnimationFrame(frame);
  };
}

export interface PresenceProps extends PartProps {
  present: boolean;
  forceMount?: boolean;
  onExitComplete?: () => void;
  onEnter?: () => void;
}

export function Presence(props: PresenceProps) {
  const [mounted, setMounted] = createSignal(props.present);
  let el: HTMLElement;
  createEffect(() => {
    if (props.present) {
      setMounted(true);
      props.onEnter?.();
    } else if (el && mounted()) {
      onCleanup(afterExit(el, () => {
        setMounted(false);
        props.onExitComplete?.();
      }));
    }
  });
  return props.forceMount || mounted() || props.present ? (
    <PrimitiveBase
      asChild={props.asChild}
      class={props.class}
      data-state={props.present ? 'open' : 'closed'}
      ref={composeRefs(props.ref, (node: Element | null) => {
        if (node) el = node as HTMLElement;
      })}
    >
      {props.children}
    </PrimitiveBase>
  ) : null;
}
