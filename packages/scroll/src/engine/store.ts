// What a smooth scroll component shares with the code under it: the
// instance and its prioritized scroll callbacks (lenis/react's context
// value). The root instance is also published in a store on the global object,
// so useLenis finds it from anywhere on the page, including from a Preact
// island when the root component is in a Krate layout (or the other way
// round): each may bundle its own copy of this module.

import type { Lenis, ScrollCallback } from './lenis.js';

export type LenisContextValue = {
  lenis: Lenis;
  addCallback: (callback: ScrollCallback, priority: number) => void;
  removeCallback: (callback: ScrollCallback) => void;
};

/** A value with subscribers. */
export class Store<T> {
  private listeners: Array<(state: T) => void> = [];

  constructor(private state: T) {}

  set(state: T): void {
    this.state = state;
    for (const listener of this.listeners) listener(this.state);
  }

  subscribe(listener: (state: T) => void): () => void {
    this.listeners = [...this.listeners, listener];
    return () => {
      this.listeners = this.listeners.filter((l) => l !== listener);
    };
  }

  get(): T {
    return this.state;
  }
}

const ROOT = Symbol.for('krate.scroll.root');

/** The store of the root instance (null while none is mounted). */
export function rootLenisStore(): Store<LenisContextValue | null> {
  const g = globalThis as Record<symbol, Store<LenisContextValue | null> | undefined>;
  return (g[ROOT] ??= new Store<LenisContextValue | null>(null));
}

/** Scroll callbacks run in priority order (lower first). */
export function createScrollCallbacks(): {
  addCallback: (callback: ScrollCallback, priority: number) => void;
  removeCallback: (callback: ScrollCallback) => void;
  run: ScrollCallback;
} {
  let list: Array<{ callback: ScrollCallback; priority: number }> = [];
  return {
    addCallback(callback, priority) {
      list.push({ callback, priority });
      list.sort((a, b) => a.priority - b.priority);
    },
    removeCallback(callback) {
      list = list.filter((c) => c.callback !== callback);
    },
    run(lenis) {
      for (const { callback } of list) callback(lenis);
    },
  };
}

/**
 * Options of a component's instance: Krate's defaults under the props'
 * options. ReactLenis runs its own frame loop unless told otherwise.
 */
export function componentOptions<O extends { autoRaf?: boolean }>(options: O | undefined, autoRaf: boolean | undefined): O & { autoRaf: boolean } {
  return { ...(options as O), autoRaf: options?.autoRaf ?? autoRaf ?? true };
}

/** Sets a ref (a function or an object with `current`). */
export function assignRef<T>(ref: unknown, value: T): void {
  if (typeof ref === 'function') (ref as (v: T) => void)(value);
  else if (ref && typeof ref === 'object' && 'current' in (ref as object)) (ref as { current: T }).current = value;
}

/**
 * A stand-in for the instance `get` returns: properties read the current
 * instance, methods call it (and do nothing while none is mounted). A Krate
 * component runs once, before its smooth scroll component has mounted, so
 * useLenis() returns this instead of a value that would stay undefined.
 */
export function lenisHandle<L extends object>(get: () => L | undefined): L {
  return new Proxy({} as L, {
    get(_, key) {
      const lenis = get();
      if (!lenis) return key === 'on' ? () => noop : typeof key === 'string' && METHODS.has(key) ? noop : undefined;
      const value = (lenis as Record<PropertyKey, unknown>)[key];
      return typeof value === 'function' ? (value as (...a: unknown[]) => unknown).bind(lenis) : value;
    },
    has(_, key) {
      const lenis = get();
      return !!lenis && key in lenis;
    },
  });
}

const METHODS = new Set(['scrollTo', 'start', 'stop', 'resize', 'reset', 'destroy', 'raf', 'off']);

function noop(): undefined {
  return undefined;
}
