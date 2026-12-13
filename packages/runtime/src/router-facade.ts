// Router API for a production build that loads the SPA router apart from the
// runtime. The runtime chunk holds this module in place of router.ts, so the
// code every page needs to hydrate does not include the router; the compiler
// bundles router.ts as its own chunk (the "router chunk"), which this module
// loads once the page has settled or on the first interaction.
//
// Until the router chunk has run, the API behaves as the real router does
// before it starts: navigations are full document loads, the state comes from
// the location, and calls that need the router (prefetch, subscriptions,
// revalidation) wait for it. After that every call goes to the real router,
// which the chunk registers under Symbol.for('krate.router'), and the chunk
// replaces these functions on window with its own.

import { basePath, withBase } from './base-path.js';
import type { NavigateOptions, NavigationState } from './router.js';

/** The file name of the router chunk, next to the runtime chunk. Defined by the compiler. */
declare const __KRATE_ROUTER_CHUNK__: string | undefined;

type RouterApi = {
  push(url: string, opts?: NavigateOptions): Promise<void>;
  replace(url: string, opts?: NavigateOptions): Promise<void>;
  refresh(): Promise<void>;
  prefetch(url: string): Promise<void>;
  subscribe(fn: (s: NavigationState) => void): () => void;
  getState(): NavigationState;
  invalidate(url?: string): void;
};

const LIVE_ROUTER = Symbol.for('krate.router');

/** The runtime script that holds this module: the router chunk is its sibling. */
const runtimeScript: string =
  typeof document === 'undefined'
    ? ''
    : (document.currentScript as HTMLScriptElement | null)?.src ||
      (document.querySelector('script[src*="/chunks/runtime."]') as HTMLScriptElement | null)?.src ||
      '';

/** The started router, once the router chunk has run. */
function live(): RouterApi | null {
  const r = (globalThis as any)[LIVE_ROUTER] as RouterApi | undefined;
  return r && r !== krateRouter ? r : null;
}

/** A function the router chunk put on window in place of this module's. */
function real<T>(name: string, own: unknown): T | null {
  const f = (globalThis as any)[name];
  return typeof f === 'function' && f !== own ? (f as T) : null;
}

const waiting: Array<(r: RouterApi) => void> = [];

/**
 * Runs fn with the router, now or once the router chunk has started it. The
 * chunk is requested at once for work that cannot wait; otherwise it comes
 * when the page settles or the visitor acts (see schedule).
 */
function whenLive(fn: (r: RouterApi) => void, urgent = true): void {
  const r = live();
  if (r) fn(r);
  else {
    waiting.push(fn);
    if (urgent) loadRouter(true);
    else schedule();
  }
}

function flush(): void {
  const r = live();
  if (!r) return;
  for (const fn of waiting.splice(0)) fn(r);
}

let requested = false;

/** Loads the router chunk (once). */
function loadRouter(urgent = false): void {
  if (requested || typeof document === 'undefined' || typeof __KRATE_ROUTER_CHUNK__ === 'undefined') return;
  let url: string;
  try {
    url = new URL(__KRATE_ROUTER_CHUNK__, runtimeScript || location.href).href;
  } catch {
    return;
  }
  requested = true;
  const s = document.createElement('script');
  s.src = url;
  s.async = true;
  (s as any).fetchPriority = urgent ? 'high' : 'low';
  s.onload = flush;
  // Without the chunk the page keeps working with full-page navigations.
  s.onerror = () => s.remove();
  (document.head || document.documentElement).appendChild(s);
}

const INTERACTION_EVENTS = ['pointerdown', 'mouseover', 'touchstart', 'keydown', 'focusin'];
let scheduled = false;

/**
 * Starts loading the router chunk when the page has settled, or at the first
 * sign the visitor is about to use the page, whichever comes first.
 */
function schedule(): void {
  if (scheduled || requested || typeof document === 'undefined') return;
  scheduled = true;
  const stop = () => {
    for (const name of INTERACTION_EVENTS) document.removeEventListener(name, onInteraction, true);
  };
  const onInteraction = () => {
    stop();
    loadRouter(true);
  };
  for (const name of INTERACTION_EVENTS) document.addEventListener(name, onInteraction, { capture: true, passive: true });
  const idle = () => {
    const ric = (globalThis as any).requestIdleCallback as ((fn: () => void, o?: { timeout: number }) => void) | undefined;
    const go = () => {
      stop();
      loadRouter(false);
    };
    if (typeof ric === 'function') ric(go, { timeout: 2000 });
    else setTimeout(go, 200);
  };
  if (document.readyState === 'complete') idle();
  else window.addEventListener('load', idle, { once: true });
}

function currentState(): NavigationState {
  if (typeof location === 'undefined') return { url: '', pathname: '/', search: '', hash: '', status: 'idle' };
  const u = new URL(location.href);
  let pathname = u.pathname;
  const base = basePath();
  if (base && (pathname === base || pathname.startsWith(base + '/'))) pathname = pathname.slice(base.length) || '/';
  return { url: u.href, pathname, search: u.search, hash: u.hash, status: 'idle' };
}

export function getNavigationState(): NavigationState {
  const r = live();
  return r ? r.getState() : currentState();
}

export function subscribeNavigation(fn: (s: NavigationState) => void): () => void {
  const r = live();
  if (r) return r.subscribe(fn);
  if (typeof window === 'undefined') return () => {};
  // A hash change is the one URL change the document handles itself.
  const onHash = () => fn(currentState());
  window.addEventListener('hashchange', onHash);
  let off: (() => void) | null = null;
  let stopped = false;
  // Nothing but a hash change moves the URL until the router is there, so a
  // subscriber does not make the router load sooner.
  whenLive((router) => {
    window.removeEventListener('hashchange', onHash);
    if (stopped) return;
    off = router.subscribe(fn);
    // The URL may have moved while the router loaded.
    fn(router.getState());
  }, false);
  return () => {
    stopped = true;
    window.removeEventListener('hashchange', onHash);
    if (off) off();
  };
}

export function getHistoryState(): unknown {
  const f = real<() => unknown>('getHistoryState', getHistoryState);
  if (f) return f();
  return typeof history === 'undefined' ? null : history.state;
}

export function invalidatePrefetchCache(url?: string): void {
  const r = live();
  if (r) r.invalidate(url);
}

export function initRouter(): void {
  const f = real<() => void>('initRouter', initRouter);
  if (f) f();
  else schedule();
}

export function reinitRouter(): void {
  const f = real<() => void>('reinitRouter', reinitRouter);
  if (f) f();
  else schedule();
}

function hardNavigate(url: string, replace: boolean): void {
  if (typeof location === 'undefined') return;
  if (replace) location.replace(withBase(url));
  else location.assign(withBase(url));
}

export function navigate(url: string, opts: NavigateOptions = {}): boolean {
  const r = live();
  if (r) {
    void (opts.replace ? r.replace(url, opts) : r.push(url, opts));
    return false;
  }
  hardNavigate(url, !!opts.replace);
  return true;
}

export const krateRouter = {
  push(url: string, opts: NavigateOptions = {}): Promise<void> {
    const r = live();
    if (r) return r.push(url, opts);
    hardNavigate(url, false);
    return Promise.resolve();
  },
  replace(url: string, opts: NavigateOptions = {}): Promise<void> {
    const r = live();
    if (r) return r.replace(url, opts);
    hardNavigate(url, true);
    return Promise.resolve();
  },
  back(): void {
    if (typeof history !== 'undefined') history.back();
  },
  forward(): void {
    if (typeof history !== 'undefined') history.forward();
  },
  refresh(): Promise<void> {
    const r = live();
    if (r) return r.refresh();
    if (typeof location !== 'undefined') location.reload();
    return Promise.resolve();
  },
  prefetch(url: string): Promise<void> {
    return new Promise((resolve) => whenLive((r) => resolve(r.prefetch(url))));
  },
  subscribe: subscribeNavigation,
  getState: getNavigationState,
  invalidate: invalidatePrefetchCache,
};

if (typeof window !== 'undefined') {
  // Revalidated server data refreshes the route once the router is there; the
  // started router handles the event itself.
  window.addEventListener('krate:revalidate', () => {
    if (!live()) whenLive((r) => void r.refresh());
  });
  window.addEventListener('krate:router-ready', flush);
}
