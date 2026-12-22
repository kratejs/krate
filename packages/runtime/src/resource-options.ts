// createResource with options: shared cache entries and initial data.
//
// resource.ts calls optionResource only when a call passes options. A build
// whose code never does leaves this module and that call out, so a plain
// createResource costs nothing extra.
import { createSignal, createEffect, onCleanup } from './signal.js';
import { suspenseHook } from './resource.js';
import type { ResourceActions, ResourceFetcher, ResourceReturn } from './resource.js';

/** One part, or a list of parts from general to specific: `['user', id]`. */
export type ResourceKey = string | number | readonly unknown[];

export interface ResourceOptions<T = any> {
  /**
   * Shares the data with every resource of the same key and source value.
   * The source value is added to the key: `key: 'user'` with the source `7`
   * is the entry `['user', 7]`.
   */
  key?: ResourceKey;
  /** How long an entry stays after its last reader is gone, in ms (default 5 minutes). */
  keepFor?: number;
  /** Data younger than this is not requested again on its own, in ms (default 5000). */
  staleTime?: number;
  /**
   * The data to start with, such as a value from the server: there is no
   * loading state and no first request. It belongs to the first source value.
   * Shared data that is already there wins over it.
   */
  initialData?: T;
  /** Requests the data once in the background although there is `initialData`. */
  refreshInitialData?: boolean;
}

/** Boxed, so that undefined is a value a fetcher may return. */
interface Box<T> {
  v: T;
}

interface Reader<T> {
  fetch(signal: AbortSignal): Promise<T>;
  options: ResourceOptions<T>;
}

type State = ResourceReturn<unknown>['state'];

const store = new Map<string, Entry<any>>();

/** Stable text of a key part: objects with the same content are equal. */
function part(value: unknown): string {
  return String(
    typeof value === 'bigint'
      ? value + 'n'
      : JSON.stringify(value, (_, v) =>
          v && typeof v === 'object' && !Array.isArray(v)
            ? Object.fromEntries(Object.keys(v).sort().map((k) => [k, v[k]]))
            : v,
        ),
  );
}

/** One line per part, so the text of a key prefix is a prefix of the text. */
function keyText(key: ResourceKey): string {
  return (Array.isArray(key) ? key : [key]).map((p) => part(p) + '\n').join('');
}

/** The data of one key (or of one resource without a key) and its request. */
class Entry<T> {
  readers = new Set<Reader<T>>();
  /** Resolves when the entry has settled, also after a replaced or aborted request. */
  request: Promise<void> | null = null;
  private done: (() => void) | undefined;
  /** When the last request settled; 0 when the data is out of date. */
  at = 0;
  readonly data;
  readonly loading;
  readonly error = createSignal<unknown>(undefined);
  readonly state;
  private busy: boolean;
  private controller: AbortController | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private text?: string,
    private box?: Box<T>,
  ) {
    this.busy = !box;
    this.data = createSignal(box);
    this.loading = createSignal(!box);
    this.state = createSignal<State>(box ? 'ready' : 'unresolved');
  }

  /** The current data, without subscribing to it. */
  peek(): Box<T> | undefined {
    return this.box;
  }

  write(value: T): void {
    if (this.box && Object.is(this.box.v, value)) return;
    this.box = { v: value };
    this.data[1](this.box);
  }

  /** Initial data for an entry whose first request is still running. */
  seed(box: Box<T>): void {
    if (this.box) return;
    this.busy = false;
    this.write(box.v);
    this.loading[1](false);
    this.state[1](this.request ? 'refreshing' : 'ready');
  }

  join(reader: Reader<T>, force: boolean): void {
    clearTimeout(this.timer);
    this.readers.add(reader);
    if (force) this.load(false);
    else if (!this.request && this.stale(reader)) this.load(true);
  }

  leave(reader: Reader<T>): void {
    this.readers.delete(reader);
    // A reader that comes back in the same task keeps the request.
    queueMicrotask(() => {
      if (this.readers.size) return;
      this.abort();
      if (!this.text) return;
      const ms = reader.options.keepFor ?? 300_000;
      if (!this.box || ms <= 0) this.drop();
      // Longer than a timer can wait: kept for the life of the page.
      else if (ms < 2 ** 31) {
        clearTimeout(this.timer);
        this.timer = setTimeout(() => this.drop(), ms);
      }
    });
  }

  /** Marks the data out of date: requested again when read, else forgotten. */
  invalidate(): Promise<void> | null {
    if (this.readers.size) {
      this.load(true);
      return this.request;
    }
    this.drop();
    return null;
  }

  private stale(reader: Reader<T>): boolean {
    return !this.box || Date.now() - this.at >= (reader.options.staleTime ?? 5000);
  }

  private drop(): void {
    clearTimeout(this.timer);
    if (this.text && store.get(this.text) === this) store.delete(this.text);
  }

  private abort(): void {
    if (!this.controller) return;
    this.controller.abort();
    this.settle(this.box ? 'ready' : 'unresolved');
  }

  private settle(state: State, error?: unknown): void {
    this.busy = false;
    this.controller = undefined;
    this.request = null;
    this.error[1](error);
    this.state[1](state);
    this.loading[1](false);
    this.done?.();
  }

  /**
   * Starts a request with the newest reader's fetcher, in place of one in
   * flight. A quiet one leaves `loading` false while there is data to show.
   */
  load(quiet: boolean): void {
    const reader = Array.from(this.readers).pop();
    if (!reader) return;
    const loud = !quiet || !this.box || (this.busy && !!this.controller);
    this.controller?.abort();
    const controller = (this.controller = new AbortController());
    this.at = 0;
    this.state[1](this.box ? 'refreshing' : 'loading');
    if (loud) {
      this.busy = true;
      this.error[1](undefined);
      this.loading[1](true);
    }
    this.request ??= new Promise((done) => (this.done = done));
    const current = (): boolean => this.controller === controller;
    const run = async (): Promise<void> => {
      let state: State = 'ready';
      let error: unknown;
      try {
        const value = await reader.fetch(controller.signal);
        if (current()) this.write(value);
      } catch (e) {
        if ((e as Error | undefined)?.name === 'AbortError') state = this.box ? 'ready' : 'unresolved';
        else {
          state = 'error';
          error = e;
        }
      }
      if (!current()) return;
      this.at = Date.now();
      this.settle(state, error);
    };
    void run();
  }
}

export function optionResource<T, S>(
  source: (() => S) | S,
  fetcher: ResourceFetcher<T, S>,
  options: ResourceOptions<T>,
): [ResourceReturn<T>, ResourceActions<T>] {
  const [version, setVersion] = createSignal(0);
  let initial: Box<T> | undefined = options.initialData === undefined ? undefined : { v: options.initialData };
  const [entry, setEntry] = createSignal(new Entry<T>(undefined, initial));
  const owner = suspenseHook()?.current() ?? null;
  const base = options.key === undefined ? undefined : keyText(options.key);
  let current: Entry<T> | undefined;
  let force = false;
  let notified: Promise<void> | null = null;
  // What the resource showed before its source changed; shown until the new
  // data is there, as without options.
  let last: Box<T> | undefined;

  const attach = (): void => {
    version();
    const src = typeof source === 'function' ? (source as () => S)() : source;
    const forced = force;
    force = false;
    const make = (text?: string): Entry<T> => {
      const made = new Entry<T>(text, initial);
      if (initial && !options.refreshInitialData) made.at = Date.now();
      return made;
    };
    let next: Entry<T>;
    if (base !== undefined) {
      const text = src === undefined ? base : base + keyText([src]);
      next = store.get(text) ?? make(text);
      store.set(text, next);
    } else {
      next = forced && current ? current : make();
    }
    if (initial) next.seed(initial);
    initial = undefined;
    if (current && current !== next) last = current.peek() ?? last;
    current = next;
    setEntry(next);
    const reader: Reader<T> = { fetch: (signal) => fetcher(src, { signal }), options };
    onCleanup(() => next.leave(reader));
    next.join(reader, forced);
  };
  // A server render has no effects to clean up after it and shares nothing
  // between requests: it shows the resource before its first request.
  if (typeof document !== 'undefined') createEffect(attach);

  const resource = function (): T | undefined {
    const e = entry();
    const box = e.data[0]() ?? last;
    if (!box && owner && e.request && notified !== e.request) {
      notified = e.request;
      suspenseHook()?.suspend(owner, e.request);
    }
    return box?.v;
  } as ResourceReturn<T>;
  Object.defineProperties(resource, {
    loading: { get: () => entry().loading[0]() },
    error: { get: () => entry().error[0]() },
    state: { get: () => entry().state[0]() },
  });

  return [
    resource,
    {
      mutate: (fn) => {
        const e = current ?? entry();
        e.write(fn(e.peek()?.v));
      },
      refetch: () => {
        force = true;
        setVersion((v) => v + 1);
      },
    },
  ];
}

/**
 * Marks shared resources out of date. `'user'` matches every key that starts
 * with it (`['user', 7]`), `['user', 7]` only that user's; without a key all
 * of them match. The ones on the page are requested again, the others are
 * forgotten. Resolves when those requests are done.
 */
export async function invalidateResources(key?: ResourceKey, options?: { exact?: boolean }): Promise<void> {
  const text = key === undefined ? '' : keyText(key);
  const hit = Array.from(store).filter(([k]) => (options?.exact ? k === text : k.startsWith(text)));
  await Promise.all(hit.map(([, e]) => e.invalidate()));
}
