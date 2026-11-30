// The engine is bundled for the browser like an npm dependency, so it uses
// the page's Krate runtime from the global object instead of importing a
// second copy (as @krate/konva's engine does).

export interface KrateRuntime {
  createSignal<T>(initial: T): [() => T, (next: T | ((prev: T) => T)) => void];
  createEffect(fn: () => void): () => void;
  createRoot<T>(fn: (dispose: () => void) => T): T;
  onCleanup(fn: () => void): void;
  untrack<T>(fn: () => T): T;
  krateSetRef?(ref: unknown, value: unknown): () => void;
  krateSetExitHook?(hook: ExitHook | null): void;
}

/** What the runtime asks before it removes an element: keep it for an exit animation? */
export interface ExitHook {
  /** Returns true to keep `el` in the document; `done` removes it later. */
  exit(el: Element, done: () => void): boolean;
  /** `el` is shown again (a conditional switched back) before its exit finished. */
  cancel?(el: Element): void;
}

// Every runtime function is read as a member of globalThis written out in
// full (globalThis.createEffect), so the production build, which keeps only
// the runtime exports a site's code reads, sees each one.

/** The page runtime, or null outside a Krate page (tests install it). */
export function rt(): KrateRuntime | null {
  return typeof (globalThis as any).createEffect === 'function' ? ((globalThis as any) as KrateRuntime) : null;
}

export function untrack<T>(fn: () => T): T {
  return typeof (globalThis as any).untrack === 'function' ? (globalThis as any).untrack(fn) : fn();
}

/** Runs `fn` now and again whenever a signal it reads changes; returns the dispose. */
export function effect(fn: () => void): () => void {
  if (typeof (globalThis as any).createEffect !== 'function' || typeof (globalThis as any).createRoot !== 'function') {
    fn();
    return () => {};
  }
  return (globalThis as any).createRoot((dispose: () => void) => {
    (globalThis as any).createEffect(fn);
    return dispose;
  });
}

/** Attaches `value` to a ref (object, callback or Krate variable setter); returns the detach. */
export function setRef(ref: unknown, value: unknown): () => void {
  if (ref == null) return () => {};
  if (typeof (globalThis as any).krateSetRef === 'function') return (globalThis as any).krateSetRef(ref, value);
  if (typeof ref === 'function') {
    const cleanup = (ref as (v: unknown) => unknown)(value);
    return () => {
      if (typeof cleanup === 'function') cleanup();
      else (ref as (v: unknown) => unknown)(null);
    };
  }
  (ref as { current: unknown }).current = value;
  return () => {
    if ((ref as { current: unknown }).current === value) (ref as { current: unknown }).current = null;
  };
}

let installed: ExitHook | null = null;

/** Installs the exit hook in the page runtime once (older runtimes remove at once). */
export function installExitHook(hook: ExitHook): void {
  if (installed) return;
  if (typeof (globalThis as any).krateSetExitHook === 'function') {
    installed = hook;
    (globalThis as any).krateSetExitHook(hook);
  }
}
