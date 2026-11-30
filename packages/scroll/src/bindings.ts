// lenis/react's ReactLenis, useLenis and LenisContext, written once against
// the hooks React and Preact share: the island build passes Preact's, the
// React build React's.

import {
  Lenis,
  componentOptions,
  createScrollCallbacks,
  rootLenisStore,
  type LenisContextValue,
  type LenisOptions,
  type ScrollCallback,
  type Scrolling,
} from '@krate/scroll/engine';

export interface HookLibrary {
  createContext<T>(value: T): any;
  createElement(type: any, props: any, ...children: any[]): any;
  forwardRef(render: (props: any, ref: any) => any): any;
  useCallback<T>(fn: T, deps: unknown[]): T;
  useContext(context: any): any;
  useEffect(effect: () => void | (() => void), deps?: unknown[]): void;
  useImperativeHandle(ref: any, create: () => unknown, deps?: unknown[]): void;
  useRef<T>(initial: T): { current: T };
  useState<T>(initial: T): [T, (v: T) => void];
}

export type LenisRef = {
  /** The wrapper div (when `root` is false or 'asChild'). */
  wrapper: HTMLDivElement | null;
  /** The content div (when `root` is false or 'asChild'). */
  content: HTMLDivElement | null;
  lenis?: Lenis;
};

export type LenisPropsBase = {
  /** A page (window) instance; 'asChild' renders the wrapper and content divs. @default false */
  root?: boolean | 'asChild';
  options?: LenisOptions;
  /** @default true @deprecated use options.autoRaf */
  autoRaf?: boolean;
  className?: string;
  children?: unknown;
  [attr: string]: unknown;
};

type Snapshot = {
  scroll: number;
  progress: number;
  velocity: number;
  direction: 1 | -1 | 0;
  limit: number;
  isScrolling: Scrolling;
  isStopped: boolean;
};

const empty: Snapshot = { scroll: 0, progress: 0, velocity: 0, direction: 0, limit: 0, isScrolling: false, isStopped: false };

/** Scroll state accessors (the shape of Krate's createScrollState). */
export type ScrollState = { [K in keyof Snapshot]: () => Snapshot[K] };

export function createLenisBindings(R: HookLibrary) {
  const LenisContext = R.createContext<LenisContextValue | null>(null);

  function useRootStore(): LenisContextValue | null {
    const store = rootLenisStore();
    const [state, setState] = R.useState(store.get());
    R.useEffect(() => {
      setState(store.get());
      return store.subscribe((s) => setState(s));
    }, [store]);
    return state;
  }

  const ReactLenis = R.forwardRef(({ children, root = false, options = {}, autoRaf = true, className = '', ...props }: LenisPropsBase, ref: unknown) => {
    const wrapperRef = R.useRef<HTMLDivElement | null>(null);
    const contentRef = R.useRef<HTMLDivElement | null>(null);
    const [lenis, setLenis] = R.useState<Lenis | undefined>(undefined);

    R.useImperativeHandle(ref, () => ({ wrapper: wrapperRef.current, content: contentRef.current, lenis }), [lenis]);

    R.useEffect(() => {
      const instance = new Lenis({
        ...componentOptions(options, autoRaf),
        ...(wrapperRef.current && contentRef.current ? { wrapper: wrapperRef.current, content: contentRef.current } : {}),
      });
      setLenis(instance);
      return () => {
        instance.destroy();
        setLenis(undefined);
      };
    }, [autoRaf, JSON.stringify({ ...options, wrapper: null, content: null })]);

    const callbacks = R.useRef(createScrollCallbacks()).current;
    const addCallback = R.useCallback((cb: ScrollCallback, priority: number) => callbacks.addCallback(cb, priority), []);
    const removeCallback = R.useCallback((cb: ScrollCallback) => callbacks.removeCallback(cb), []);

    R.useEffect(() => {
      if (root && lenis) {
        const store = rootLenisStore();
        const value = { lenis, addCallback, removeCallback };
        store.set(value);
        return () => {
          if (store.get() === value) store.set(null);
        };
      }
    }, [root, lenis, addCallback, removeCallback]);

    R.useEffect(() => {
      if (!lenis) return;
      return lenis.on('scroll', callbacks.run);
    }, [lenis]);

    if (!children) return null;
    return R.createElement(
      LenisContext.Provider,
      { value: { lenis, addCallback, removeCallback } },
      root && root !== 'asChild'
        ? children
        : R.createElement(
            'div',
            { ref: wrapperRef, className: `${className} ${lenis?.className ?? ''}`.trim(), ...props },
            R.createElement('div', { ref: contentRef }, children),
          ),
    );
  });

  const fallback = {} as Partial<LenisContextValue>;

  /**
   * The nearest instance (or the root one), re-rendering when it changes;
   * `callback` runs on every scroll event, lower `priority` first.
   */
  function useLenis(callback?: ScrollCallback, deps: unknown[] = [], priority = 0): Lenis | undefined {
    const local = R.useContext(LenisContext) as LenisContextValue | null;
    const rootValue = useRootStore();
    const { lenis, addCallback, removeCallback } = local ?? rootValue ?? fallback;
    R.useEffect(() => {
      if (!(callback && addCallback && removeCallback && lenis)) return;
      addCallback(callback, priority);
      callback(lenis);
      return () => removeCallback(callback);
    }, [lenis, addCallback, removeCallback, priority, ...deps, callback]);
    return lenis;
  }

  /** Krate's createLenis as a hook: a getter of the nearest instance. */
  function createLenis(): () => Lenis | undefined {
    const lenis = useLenis();
    return () => lenis;
  }

  /** Krate's createScrollState as a hook: re-renders on every scroll event. */
  function createScrollState(priority = 0): ScrollState {
    const [state, setState] = R.useState<Snapshot>(empty);
    const last = R.useRef<Snapshot>(empty);
    // A stable callback: useLenis re-subscribes when its callback changes.
    const onScroll = R.useCallback((l: Lenis) => {
      const next: Snapshot = {
        scroll: l.scroll,
        progress: l.progress,
        velocity: l.velocity,
        direction: l.direction,
        limit: l.limit,
        isScrolling: l.isScrolling,
        isStopped: l.isStopped,
      };
      const prev = last.current;
      if ((Object.keys(next) as Array<keyof Snapshot>).every((k) => next[k] === prev[k])) return;
      last.current = next;
      setState(next);
    }, []);
    useLenis(onScroll, [], priority);
    return {
      scroll: () => state.scroll,
      progress: () => state.progress,
      velocity: () => state.velocity,
      direction: () => state.direction,
      limit: () => state.limit,
      isScrolling: () => state.isScrolling,
      isStopped: () => state.isStopped,
    };
  }

  return { LenisContext, ReactLenis, useLenis, createLenis, createScrollState };
}
