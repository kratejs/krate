import { createSignal, createEffect, onCleanup } from './signal.js';
import { optionResource } from './resource-options.js';
import type { OptionResourceActions, ResourceOptions } from './resource-options.js';

export interface ResourceReturn<T> {
  (): T | undefined;
  loading: boolean;
  error: unknown;
  state: 'unresolved' | 'loading' | 'ready' | 'error' | 'refreshing';
}

export type ResourceFetcher<T, S> = (source: S, opts?: { signal?: AbortSignal }) => Promise<T>;

export interface ResourceActions<T> {
  mutate: (fn: (prev: T | undefined) => T) => void;
  refetch: () => void;
}

// Bridge to the optional Suspense module (shipped as a separate bundle). When
// present, a resource read while loading suspends the Suspense boundary around
// the read or the component that created it.
interface SuspenseHook {
  /** Where a resource is created. */
  current(): unknown;
  /** Without a promise the resource waits for the browser (a server render). */
  suspend(creator: unknown, promise: PromiseLike<unknown> | null): void;
}

export function suspenseHook(): SuspenseHook | undefined {
  return (globalThis as { __krateSuspenseHook?: SuspenseHook }).__krateSuspenseHook;
}

export function createResource<T, S = void>(
  source: (() => S) | S,
  fetcher: ResourceFetcher<T, S>,
  options: ResourceOptions<T>,
): [ResourceReturn<T>, OptionResourceActions<T>];
export function createResource<T, S = void>(
  source: (() => S) | S,
  fetcher: ResourceFetcher<T, S>,
  options?: undefined,
): [ResourceReturn<T>, ResourceActions<T>];
export function createResource<T, S = void>(
  source: (() => S) | S,
  fetcher: ResourceFetcher<T, S>,
  options?: ResourceOptions<T>,
): [ResourceReturn<T>, ResourceActions<T>] {
  // The compiler takes this line and its import out of a build that passes
  // no options (crates/krate-bundler/src/lean_runtime.rs).
  if (options) return optionResource(source, fetcher, options);
  const [data, setData] = createSignal<T | undefined>(undefined);
  const [loading, setLoading] = createSignal(true);
  const [error, setError] = createSignal<unknown>(undefined);
  const [state, setState] = createSignal<ResourceReturn<T>['state']>('unresolved');
  const [version, setVersion] = createSignal(0);

  let abortController: AbortController | undefined;
  const owner = suspenseHook()?.current() ?? null;
  let inflight: Promise<void> | null = null;

  const getSourceValue = (): S => {
    return typeof source === 'function' ? (source as () => S)() : source;
  };

  const fetch = (): Promise<void> => {
    const run = doFetch();
    inflight = run;
    run.then(() => {
      if (inflight === run) inflight = null;
    });
    return run;
  };

  const doFetch = async (): Promise<void> => {
    if (abortController) {
      abortController.abort();
    }
    abortController = new AbortController();

    // Fix 2.3: Capture local reference so concurrent fetches don't interfere
    // with the abort check after await
    const controller = abortController;

    const src = getSourceValue();
    setState(version() > 0 ? 'refreshing' : 'loading');
    setLoading(true);
    setError(undefined);

    try {
      const result = await fetcher(src, { signal: controller.signal });
      if (!controller.signal.aborted) {
        setData(() => result);
        setState('ready');
      }
    } catch (e: any) {
      if (e?.name !== 'AbortError' && !controller.signal.aborted) {
        setError(e);
        setState('error');
      }
    } finally {
      if (!controller.signal.aborted) {
        setLoading(false);
      }
    }
  };

  // Auto-fetch when source changes
  createEffect(() => {
    // Read source to track it for reactivity
    if (typeof source === 'function' && source.length === 0) {
      (source as () => S)();
    }
    // Read version to track refetches
    version();
    fetch();
    onCleanup(() => {
      if (abortController) {
        abortController.abort();
        abortController = undefined;
      }
    });
  });

  // Note: use Object.defineProperties, NOT Object.assign, for these getters.
  // Object.assign evaluates source getters via [[Set]] and copies the *value*
  // as a plain data property, snapshotting state/loading/error once at creation
  // so they never track reactive updates. defineProperties installs live accessors.
  const resource = function (): T | undefined {
    if (inflight) suspenseHook()?.suspend(owner, inflight);
    return data();
  } as ResourceReturn<T>;
  Object.defineProperties(resource, {
    loading: { get: () => loading() },
    error: { get: () => error() },
    state: { get: () => state() },
  });

  const actions: ResourceActions<T> = {
    mutate: (fn: (prev: T | undefined) => T) => {
      setData(fn);
    },
    refetch: () => {
      setVersion(v => v + 1);
    },
  };

  return [resource, actions];
}
