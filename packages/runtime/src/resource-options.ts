// createResource with options: shared cache entries, initial data,
// retries, automatic refetches and optimistic updates.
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
  /**
   * Tries a failed request again: how many times, or a function that gets
   * the error and the number of failures so far and returns whether to try
   * again (or the wait in ms). Off by default. Aborted requests are never
   * tried again. With a count, nor is a thrown Response with a 4xx status
   * other than 408 and 429.
   */
  retry?: number | ((error: unknown, failures: number) => boolean | number);
  /** Requests data older than `staleTime` when the visitor comes back to the page. */
  refetchOnFocus?: boolean;
  /** Requests data older than `staleTime` when the network comes back. */
  refetchOnReconnect?: boolean;
  /** Requests the data this long after the last request, in ms; not while the tab is hidden. */
  refetchInterval?: number;
}

/** The actions of a resource with options. */
export interface OptionResourceActions<T> extends ResourceActions<T> {
  /**
   * Shows `change` at once and runs `request`. When the request fails, the
   * change is taken back, and only it: other changes stay. Afterwards the data
   * is requested again. Resolves or rejects as `request` does. `change` may run
   * more than once and must return new data, not edit what it gets.
   */
  optimistic: <R>(
    change: (prev: T | undefined) => T,
    request: () => R | Promise<R>,
    options?: { refetch?: boolean },
  ) => Promise<R>;
}

/** Boxed, so that undefined is a value a fetcher may return. */
interface Box<T> {
  v: T;
}

interface Reader<T> {
  fetch(signal: AbortSignal): Promise<T>;
  options: ResourceOptions<T>;
}

/** A change on top of the data; one that is done waits for those before it. */
interface Change<T> {
  fn: (prev: T | undefined) => T;
  done: boolean;
}

type State = ResourceReturn<unknown>['state'];

/** The longest wait a browser timer can do. */
const MAX_TIMER = 2 ** 31 - 1;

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

/** The Retry-After of a thrown Response, or of an error that carries one, in ms. */
function retryAfter(e: any): number | undefined {
  const headers = e?.headers ?? e?.response?.headers;
  const text = typeof headers?.get === 'function' ? headers.get('retry-after') : undefined;
  if (!text) return undefined;
  const ms = /^\s*\d+\s*$/.test(text) ? Number(text) * 1000 : Date.parse(text) - Date.now();
  return Number.isNaN(ms) ? undefined : Math.max(0, ms);
}

/** The wait before the next try in ms, or undefined for no more tries. */
function retryWait(retry: ResourceOptions['retry'], e: any, failures: number): number | undefined {
  const status = e?.status ?? e?.response?.status;
  const again =
    typeof retry === 'function'
      ? retry(e, failures)
      : failures <= (retry ?? 0) && !(status >= 400 && status < 500 && status !== 408 && status !== 429);
  if (again === false) return undefined;
  if (typeof again === 'number') return again;
  // 1s, 2s, 4s up to 30s, less a random part so that clients spread out.
  const backoff = Math.min(30_000, 500 * 2 ** failures);
  return retryAfter(e) ?? backoff * (0.5 + Math.random() / 2);
}

function sleep(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((done) => {
    const timer = setTimeout(done, Math.min(ms, MAX_TIMER));
    signal.addEventListener('abort', () => {
      clearTimeout(timer);
      done();
    });
  });
}

/** Runs a reader's automatic refetches; returns the function that stops them. */
function watch(entry: Entry<any>, reader: Reader<any>): () => void {
  const { refetchOnFocus, refetchOnReconnect, refetchInterval: every } = reader.options;
  const stop: Array<() => void> = [];
  const on = (target: EventTarget, type: string, fn: () => void): void => {
    target.addEventListener(type, fn);
    stop.push(() => target.removeEventListener(type, fn));
  };
  const visible = (): boolean => document.visibilityState !== 'hidden';
  const refresh = (): void => {
    if (visible() && !entry.request && entry.old(reader)) entry.load(true);
  };
  if (refetchOnFocus) {
    on(window, 'focus', refresh);
    on(document, 'visibilitychange', refresh);
  }
  if (refetchOnReconnect) on(window, 'online', refresh);
  if (every && every > 0) {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let ended = false;
    const tick = (): void => {
      clearTimeout(timer);
      if (ended || !visible()) return;
      const left = entry.at + every - Date.now();
      if (left <= 0 && !entry.request) entry.load(true);
      if (entry.request) void entry.request.then(tick);
      else timer = setTimeout(tick, Math.min(left, MAX_TIMER));
    };
    on(document, 'visibilitychange', tick);
    stop.push(() => {
      ended = true;
      clearTimeout(timer);
    });
    tick();
  }
  return () => stop.forEach((fn) => fn());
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
  /** What the server last sent, with the changes that are done. */
  private base: Box<T> | undefined;
  private changes: Change<T>[] = [];
  /** Whether to request the data when the last running change has ended. */
  private again = false;
  private controller: AbortController | undefined;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(
    private text?: string,
    private box?: Box<T>,
  ) {
    this.base = box;
    this.busy = !box;
    this.data = createSignal(box);
    this.loading = createSignal(!box);
    this.state = createSignal<State>(box ? 'ready' : 'unresolved');
  }

  /** The current data, without subscribing to it. */
  peek(): Box<T> | undefined {
    return this.box;
  }

  /** Shows the data with the changes on top of it. */
  private show(): void {
    while (this.changes[0]?.done) this.base = { v: this.changes.shift()!.fn(this.base?.v) };
    let box = this.base;
    for (const c of this.changes) box = { v: c.fn(box?.v) };
    if (box && this.box && Object.is(box.v, this.box.v)) return;
    this.box = box;
    this.data[1](box);
  }

  write(value: T): void {
    this.base = { v: value };
    this.show();
  }

  mutate(fn: (prev: T | undefined) => T): void {
    this.changes.push({ fn, done: true });
    this.show();
  }

  async optimistic<R>(change: (prev: T | undefined) => T, request: () => R | Promise<R>, refetch: boolean): Promise<R> {
    const c: Change<T> = { fn: change, done: false };
    this.changes.push(c);
    try {
      this.show();
      const result = await request();
      c.done = true;
      return result;
    } finally {
      if (!c.done) this.changes.splice(this.changes.indexOf(c), 1);
      this.again ||= refetch;
      this.show();
      // Data requested before the change was made may not have it.
      if (!this.running() && (this.again || this.request)) this.load(true);
    }
  }

  private running(): boolean {
    return this.changes.some((c) => !c.done);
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
    else if (!this.request && (!this.box || this.old(reader))) this.load(true);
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
      else if (ms <= MAX_TIMER) {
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

  /** Whether the last request is longer ago than the reader's staleTime. */
  old(reader: Reader<T>): boolean {
    return Date.now() - this.at >= (reader.options.staleTime ?? 5000);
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
    this.at = 0;
    this.again = false;
    const reader = Array.from(this.readers).pop();
    if (!reader) return;
    const loud = !quiet || !this.box || (this.busy && !!this.controller);
    this.controller?.abort();
    const controller = (this.controller = new AbortController());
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
      for (let failures = 1; ; failures++) {
        try {
          const value = await reader.fetch(controller.signal);
          // While changes run it is not known whether the server has them:
          // the data is requested again after the last one.
          if (current()) {
            if (this.box && this.running()) this.again = true;
            else this.write(value);
          }
          break;
        } catch (e) {
          if (!current()) return;
          if ((e as Error | undefined)?.name === 'AbortError') {
            state = this.box ? 'ready' : 'unresolved';
            break;
          }
          const wait = retryWait(reader.options.retry, e, failures);
          if (wait === undefined) {
            state = 'error';
            error = e;
            break;
          }
          await sleep(wait, controller.signal);
          if (!current()) return;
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
): [ResourceReturn<T>, OptionResourceActions<T>] {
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
    next.join(reader, forced);
    const stop = watch(next, reader);
    onCleanup(() => {
      stop();
      next.leave(reader);
    });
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
      mutate: (fn) => (current ?? entry()).mutate(fn),
      optimistic: (change, request, opts) =>
        (current ?? entry()).optimistic(change, request, opts?.refetch !== false),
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
