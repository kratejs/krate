import { createEffect, createSignal, onCleanup, onMount, untrack, createContext } from '@krate/runtime';
import {
  Lenis,
  assignRef,
  componentOptions,
  createScrollCallbacks,
  lenisHandle,
  rootLenisStore,
  type LenisContextValue,
  type LenisOptions,
  type ScrollCallback,
} from '@krate/scroll/engine';

/** What <SmoothScroll> gives the components under it. */
export interface KrateLenisContext {
  lenis: () => Lenis | undefined;
  addCallback: (callback: ScrollCallback, priority: number) => void;
  removeCallback: (callback: ScrollCallback) => void;
}

export const KrateLenisScope = createContext<KrateLenisContext | null>(null);

export type LenisRef = {
  /** The wrapper div (when `root` is false or 'asChild'). */
  wrapper: HTMLDivElement | null;
  /** The content div (when `root` is false or 'asChild'). */
  content: HTMLDivElement | null;
  lenis?: Lenis;
};

export interface SmoothScrollProps {
  /** A page (window) instance; 'asChild' renders the wrapper and content divs. @default false */
  root?: boolean | 'asChild';
  options?: LenisOptions;
  /** @default true @deprecated use options.autoRaf */
  autoRaf?: boolean;
  class?: string;
  className?: string;
  ref?: ((value: LenisRef) => void) | { current: LenisRef | null };
  children?: any;
  [attr: string]: unknown;
}

/**
 * A smooth scroll instance for its children, or for the page with `root`.
 * The markup (none for `root`, a wrapper and a content div otherwise)
 * renders on the server; the instance starts once the component is in the
 * document and is destroyed when it unmounts. In a layout, a `root` instance
 * stays across soft navigations and the router scrolls through it.
 */
export function SmoothScroll(props: SmoothScrollProps) {
  const [lenis, setLenis] = createSignal<Lenis | undefined>(undefined);
  const callbacks = createScrollCallbacks();
  const scope: KrateLenisContext = { lenis, addCallback: callbacks.addCallback, removeCallback: callbacks.removeCallback };
  const root = untrack(() => props.root) ?? false;
  let wrapper: HTMLDivElement | undefined;
  let content: HTMLDivElement | undefined;

  onMount(() => {
    const { options, autoRaf, ref } = untrack(() => ({ options: props.options, autoRaf: props.autoRaf, ref: props.ref }));
    const instance = new Lenis({
      ...componentOptions(options, autoRaf),
      ...(root !== true && wrapper && content ? { wrapper, content } : {}),
    });
    setLenis(instance);
    const off = instance.on('scroll', callbacks.run);
    const store = rootLenisStore();
    const shared: LenisContextValue = { lenis: instance, addCallback: callbacks.addCallback, removeCallback: callbacks.removeCallback };
    if (root) store.set(shared);
    assignRef(ref, { wrapper: wrapper ?? null, content: content ?? null, lenis: instance });
    onCleanup(() => {
      off();
      if (root && store.get() === shared) store.set(null);
      assignRef(ref, { wrapper: null, content: null, lenis: undefined });
      instance.destroy();
      setLenis(undefined);
    });
  });

  if (root === true) {
    return <KrateLenisScope.Provider value={scope}>{props.children}</KrateLenisScope.Provider>;
  }
  const { root: _r, options: _o, autoRaf: _a, class: cls, className, ref: _ref, children: _c, ...attrs } = props;
  return (
    <KrateLenisScope.Provider value={scope}>
      <div {...attrs} ref={(el: Element) => {
          wrapper = el as HTMLDivElement;
        }} class={[cls, className].filter(Boolean).join(' ') || undefined}>
        <div ref={(el: Element) => {
            content = el as HTMLDivElement;
          }}>{props.children}</div>
      </div>
    </KrateLenisScope.Provider>
  );
}

/**
 * The nearest instance as a signal: undefined until its component has
 * mounted (or while no root instance is mounted).
 */
export function createLenis(): () => Lenis | undefined {
  const scope = KrateLenisScope.useContext();
  const store = rootLenisStore();
  const [rootValue, setRootValue] = createSignal<LenisContextValue | null>(store.get());
  if (typeof window !== 'undefined') {
    const unsubscribe = store.subscribe((v) => setRootValue(() => v));
    onCleanup(unsubscribe);
  }
  return () => (scope ? scope.lenis() : rootValue()?.lenis);
}

function callbacksFor(scope: KrateLenisContext | null, lenis: Lenis): Pick<LenisContextValue, 'addCallback' | 'removeCallback'> | undefined {
  if (scope) return scope;
  const root = rootLenisStore().get();
  return root && root.lenis === lenis ? root : undefined;
}

/**
 * lenis/react's useLenis for Krate components. `callback` runs with the
 * instance once it is mounted and on every scroll event after, lower
 * `priority` first. A Krate component runs once, so the return value is a
 * live handle: it reads and calls the current instance (its methods do
 * nothing while none is mounted). `deps` is accepted for compatibility; the
 * callback reads signals directly.
 */
export function useLenis(callback?: ScrollCallback, _deps?: unknown[], priority = 0): Lenis {
  const scope = KrateLenisScope.useContext();
  const get = createLenis();
  if (callback && typeof window !== 'undefined') {
    createEffect(() => {
      const lenis = get();
      if (!lenis) return;
      const cbs = untrack(() => callbacksFor(scope, lenis));
      if (cbs) cbs.addCallback(callback, priority);
      else lenis.on('scroll', callback);
      untrack(() => callback(lenis));
      onCleanup(() => {
        if (cbs) cbs.removeCallback(callback);
        else lenis.off('scroll', callback);
      });
    });
  }
  return lenisHandle(get);
}

/** The scroll state of the nearest instance as signals, updated on every scroll event. */
export interface ScrollState {
  scroll: () => number;
  progress: () => number;
  velocity: () => number;
  direction: () => 1 | -1 | 0;
  limit: () => number;
  isScrolling: () => boolean | 'native' | 'smooth';
  isStopped: () => boolean;
}

export function createScrollState(priority = 0): ScrollState {
  const [scroll, setScroll] = createSignal(0);
  const [progress, setProgress] = createSignal(0);
  const [velocity, setVelocity] = createSignal(0);
  const [direction, setDirection] = createSignal<1 | -1 | 0>(0);
  const [limit, setLimit] = createSignal(0);
  const [isScrolling, setIsScrolling] = createSignal<boolean | 'native' | 'smooth'>(false);
  const [isStopped, setIsStopped] = createSignal(false);
  useLenis(
    (l) => {
      setScroll(l.scroll);
      setProgress(l.progress);
      setVelocity(l.velocity);
      setDirection(l.direction);
      setLimit(l.limit);
      setIsScrolling(l.isScrolling);
      setIsStopped(l.isStopped);
    },
    [],
    priority,
  );
  // Wrapped: the compiler reads a bare signal getter in an object as its value.
  return {
    scroll: () => scroll(),
    progress: () => progress(),
    velocity: () => velocity(),
    direction: () => direction(),
    limit: () => limit(),
    isScrolling: () => isScrolling(),
    isStopped: () => isStopped(),
  };
}
