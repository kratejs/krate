// Krate SPA router.
//
// Intercepts clicks on compiled <Link> anchors (a[data-krate-link]) and GET
// form submissions, fetches the target document, and swaps the app shell in
// place. All router state lives at module scope so `reinitRouter()` (called
// by every page's hydration script) only refreshes per-page bindings and never
// loses the prefetch cache, saved scroll positions or the in-flight navigation.

import { basePath, withBase } from './base-path.js';
import { siteConfig, type KrateRuntimeConfig } from './site-config.js';
import type { SwapOptions } from './island-swap.js';

/**
 * The shared runtime chunk is loaded once and must persist across SPA
 * navigations. Page-specific hydration scripts, in contrast, must be
 * re-executed on every visit (against the freshly swapped DOM), so they are
 * removed before loading a new page and re-appended.
 */
const RUNTIME_CHUNK_RE = /\/chunks\/(?:runtime|router)\.[^/]+\.js$/;

/**
 * Scripts that stay loaded across navigations: the runtime and the shared
 * component chunks (chunks/c/), which only register the hydration code page
 * scripts call. Each runs once per document.
 */
const PERSISTENT_SCRIPT_RE = /\/chunks\/(?:(?:runtime|router)\.[^/]+|c\/[^/]+)\.js$/;

/**
 * A production build that knows the site has no intercepting routes, or has
 * View Transitions off, bundles the runtime with these names defined as true,
 * so the code behind the checks is dropped (see the compiler's
 * runtime_shake.go). Left undefined, as in the prebuilt bundles, everything
 * stays. The checks are written out at each use: esbuild folds a bare typeof
 * of a defined name there, but does not inline a constant that holds it.
 */
declare const __KRATE_NO_INTERCEPT__: true | undefined;
declare const __KRATE_NO_VIEW_TRANSITIONS__: true | undefined;
declare const __KRATE_NO_DEV__: true | undefined;
declare const __KRATE_NO_VIEWPORT_PREFETCH__: true | undefined;
declare const __KRATE_NO_GET_FORMS__: true | undefined;
declare const __KRATE_NO_LOADING_OVERLAY__: true | undefined;

function runtimeConfig(): KrateRuntimeConfig {
  return siteConfig();
}

/** Strips the base path from a pathname so route comparisons are consistent. */
export function stripBase(pathname: string): string {
  const bp = basePath();
  if (bp && (pathname === bp || pathname.startsWith(bp + '/'))) {
    const rest = pathname.slice(bp.length);
    return rest === '' ? '/' : rest;
  }
  return pathname;
}

/** Compares two pathnames ignoring a trailing slash ("/a/" equals "/a"). */
function normPath(p: string): string {
  return p.length > 1 && p.endsWith('/') ? p.slice(0, -1) : p;
}

function devWarn(msg: string): void {
  if (typeof __KRATE_NO_DEV__ !== 'undefined') return;
  if (!runtimeConfig().dev) return;
  try {
    console.warn('[krate router] ' + msg);
  } catch {
    /* ignore */
  }
}

// Resolve an asset URL against the navigated-to page (not the current one), so
// relative srcs like "index.a1b2c3.js" load from the new page's directory.
function resolveSrc(src: string, baseUrl: string): string {
  if (/^(https?:)?\/\//.test(src) || src.startsWith('/')) {
    return new URL(src, baseUrl).href;
  }
  // Relative path: resolve against the base page's directory, accounting for
  // both "/about" and "/about/" style targets.
  let base = baseUrl;
  if (!base.endsWith('/')) {
    const idx = base.lastIndexOf('/');
    base = idx > 0 ? base.slice(0, idx + 1) : '/';
  }
  return new URL(src, base).href;
}

/**
 * The per-page hydration chunk(s) a prefetched document will need, as absolute
 * URLs, excluding the shared runtime chunk and anything already loaded. Prefetching
 * these warms the route's JS in addition to its HTML, so an SPA navigation does
 * not stall waiting on the chunk after the HTML swap.
 */
export function pageAssetURLs(html: string | Document, baseUrl: string, loaded: Set<string>): string[] {
  const doc = typeof html === 'string' ? new DOMParser().parseFromString(html, 'text/html') : html;
  const out: string[] = [];
  const seen = new Set<string>();
  const consider = (src: string | null) => {
    if (!src) return;
    let abs: string;
    try {
      abs = resolveSrc(src, baseUrl);
    } catch {
      return;
    }
    if (seen.has(abs) || loaded.has(abs) || RUNTIME_CHUNK_RE.test(abs)) return;
    seen.add(abs);
    out.push(abs);
  };
  doc.querySelectorAll('script[src]').forEach((s) => consider(s.getAttribute('src')));
  doc
    .querySelectorAll('link[rel="modulepreload"][href], link[rel="preload"][as="script"][href]')
    .forEach((l) => consider(l.getAttribute('href')));
  return out;
}

export interface NavigateOptions {
  /** Replace the current history entry instead of pushing a new one. */
  replace?: boolean;
  /** Scroll to the top (or the URL hash) after navigating (default true). */
  scroll?: boolean;
  /** State stored on the new history entry (read it with getHistoryState()). */
  state?: unknown;
}

/** Snapshot of the router state delivered to subscribeNavigation listeners. */
export interface NavigationState {
  /** Absolute URL of the rendered route. */
  url: string;
  /** Pathname without the configured base path. */
  pathname: string;
  search: string;
  hash: string;
  /** 'loading' while a navigation is in flight, 'idle' otherwise. */
  status: 'idle' | 'loading';
}

type NavKind = 'push' | 'replace' | 'pop' | 'refresh';

interface NavRequest {
  url: string;
  kind: NavKind;
  scroll: boolean;
  state?: unknown;
  /** History key of the entry being restored (pop). */
  restoreKey?: string;
  /** Skip the prefetch cache (refresh / revalidate). */
  bypassCache?: boolean;
}

interface CachedDoc {
  html: string;
  /** Final URL after redirects. */
  url: string;
  status: number;
  at: number;
  /** Parsed document from prefetch asset warming, reused at commit time. */
  doc?: Document;
}

// Router state (module scope, survives reinitRouter).
let initialized = false;

// Island bundles carry their own copy of this module, which is never
// initialized: the page's router registers itself here, and an uninitialized
// copy hands navigations to it instead of loading a new document.
const LIVE_ROUTER = Symbol.for('krate.router');

function liveRouter(): typeof krateRouter | null {
  if (initialized) return null;
  const g = globalThis as any;
  let r = g[LIVE_ROUTER];
  // The page runtime is loaded but its router has not started yet (a page
  // with islands only, before the runtime starts it): start it here. The
  // check compares krateRouter, not initRouter, so an island's copy does not
  // keep its own (unused) router start code.
  if (!r && typeof document !== 'undefined' && otherRuntime() && typeof g.initRouter === 'function') {
    try {
      g.initRouter();
    } catch (err) {
      console.error(err);
    }
    r = g[LIVE_ROUTER];
  }
  return r && r !== krateRouter ? r : null;
}

/**
 * The page runtime's navigate when this is an island's copy of the router
 * and the page has no registered router (an older runtime): it still owns
 * the history, so a navigation goes through it before falling back to a
 * full load.
 */
function pageNavigate(): ((url: string, opts?: NavigateOptions) => boolean) | null {
  const nav = (globalThis as any).navigate;
  return otherRuntime() && typeof nav === 'function' ? nav : null;
}

/** True in a copy of this module other than the one the page runtime exposes. */
function otherRuntime(): boolean {
  const pageRouter = (globalThis as any).krateRouter;
  return !!pageRouter && pageRouter !== krateRouter;
}
let navSeq = 0;
let pendingAbort: AbortController | undefined;
let keySeq = 0;
let currentKey = '';
/** pathname+search of the document currently rendered in #root. */
let renderedPath = '';
let status: 'idle' | 'loading' = 'idle';
const listeners = new Set<(s: NavigationState) => void>();

/** Prefetched documents (LRU with TTL; an entry is consumed by the navigation that uses it). */
const prefetchCache = new Map<string, CachedDoc>();
const prefetchInflight = new Map<string, Promise<void>>();
const PREFETCH_CACHE_MAX = 30;
const DEFAULT_PREFETCH_TTL = 30000;

/** Saved scroll positions keyed by history entry key (bounded). */
const scrollPositions = new Map<string, number>();
const SCROLL_HISTORY_MAX = 50;

/** Bounded set of asset URLs already emitted as `<link rel="prefetch">`. */
const prefetchedAssets = new Set<string>();
const PREFETCHED_ASSETS_MAX = 128;

/** Script URLs already loaded in this document (survives the 250-entry resource-timing cap). */
const loadedAssets = new Set<string>();
const LOADED_ASSETS_MAX = 512;

/** Trailing-slash redirects learned from responses (requested key -> canonical key). */
const canonicalUrls = new Map<string, string>();
const CANONICAL_URLS_MAX = 64;

const errorPageCache = new Map<string, string | null>();

/**
 * Documents of visited history entries, keyed by history entry key (LRU), so
 * back/forward renders without a request. Cleared by invalidatePrefetchCache().
 */
const historyDocs = new Map<string, LoadedDoc>();
const HISTORY_CACHE_MAX = 10;
/** Bumped by invalidatePrefetchCache(): a document fetched before it is stale. */
let cacheGen = 0;
/** History key of the hard-loaded first entry, until its document is stored. */
let initialKey = '';

let prefetchTimers = new Map<Element, ReturnType<typeof setTimeout>>();
let prefetchObserver: IntersectionObserver | null = null;
let loadingOverlay: Node[] = [];
let loadingTimer: ReturnType<typeof setTimeout> | undefined;

/** Output prefix of intercepting-route fragments (see the compiler's parallel.go). */
const INTERCEPT_PREFIX = '_krate/i';
const PREFETCH_DELAY = 65;
/** How long a navigation must be pending before the loading.tsx UI shows. */
const LOADING_DELAY_MS = 100;
/** Attribute set on <html> while a navigation is loading. */
const NAVIGATING_ATTR = 'data-krate-navigating';

function now(): number {
  return typeof performance !== 'undefined' && performance.now ? performance.now() : Date.now();
}

function newKey(): string {
  keySeq++;
  return Date.now().toString(36) + '-' + keySeq.toString(36);
}

function cacheKey(url: string): string {
  try {
    const u = new URL(url, location.href);
    u.hash = '';
    return u.href;
  } catch {
    return url;
  }
}

/** Resolves a cache key through any learned trailing-slash redirect. */
function fetchKey(key: string): string {
  return canonicalUrls.get(key) || key;
}

/** Records a same-origin trailing-slash redirect so later fetches skip the 301. */
function noteSlashRedirect(requestedKey: string, finalUrl: string): void {
  const finalKey = cacheKey(finalUrl);
  if (finalKey === requestedKey) return;
  try {
    const a = new URL(requestedKey);
    const b = new URL(finalKey);
    if (a.origin !== b.origin || a.search !== b.search) return;
    if (normPath(a.pathname) !== normPath(b.pathname)) return;
  } catch {
    return;
  }
  canonicalUrls.delete(requestedKey);
  if (canonicalUrls.size >= CANONICAL_URLS_MAX) {
    const oldest = canonicalUrls.keys().next().value;
    if (oldest !== undefined) canonicalUrls.delete(oldest);
  }
  canonicalUrls.set(requestedKey, finalKey);
}

function rememberAsset(url: string): void {
  if (!url || loadedAssets.has(url) || loadedAssets.size >= LOADED_ASSETS_MAX) return;
  loadedAssets.add(url);
}

function pathOf(url: string): string {
  const u = new URL(url, location.href);
  return normPath(u.pathname) + u.search;
}

function hardNavigate(url: string, replace = false): void {
  const hook = (globalThis as any).__krateHardNavigate;
  if (typeof hook === 'function') {
    hook(url, replace);
    return;
  }
  if (replace) location.replace(url);
  else location.assign(url);
}

function historyEntry(key: string, state: unknown): Record<string, unknown> {
  return { __krate: key, state: state === undefined ? null : state };
}

function entryKey(state: unknown): string | undefined {
  if (state && typeof state === 'object' && typeof (state as any).__krate === 'string') {
    return (state as any).__krate;
  }
  return undefined;
}

/** The `state` passed to the navigation that created the current history entry. */
export function getHistoryState(): unknown {
  if (typeof history === 'undefined') return null;
  const s = history.state;
  if (entryKey(s) !== undefined) return (s as any).state;
  return s;
}

function snapshot(): NavigationState {
  const u = new URL(location.href);
  return { url: u.href, pathname: stripBase(u.pathname), search: u.search, hash: u.hash, status };
}

/** Current router state (pathname without base path, search, hash, status). */
export function getNavigationState(): NavigationState {
  const live = liveRouter();
  if (live) return live.getState();
  if (typeof location === 'undefined') {
    return { url: '', pathname: '/', search: '', hash: '', status: 'idle' };
  }
  return snapshot();
}

function emit(): void {
  if (listeners.size === 0) return;
  const s = snapshot();
  for (const fn of Array.from(listeners)) {
    try {
      fn(s);
    } catch (err) {
      console.error(err);
    }
  }
}

function setStatus(next: 'idle' | 'loading'): void {
  if (status === next) return;
  status = next;
  // Apps style the pending state with html[data-krate-navigating]; the old
  // page stays visible and interactive until the new one is ready.
  try {
    document.documentElement.toggleAttribute(NAVIGATING_ATTR, next === 'loading');
  } catch {
    /* ignore */
  }
  emit();
}

/**
 * Subscribes to navigation state changes (URL changes from SPA navigations,
 * back/forward, hash changes, and loading status). Returns an unsubscribe
 * function. The listener is not called immediately; read the current value
 * with getNavigationState().
 */
export function subscribeNavigation(fn: (s: NavigationState) => void): () => void {
  const live = liveRouter();
  if (live) return live.subscribe(fn);
  listeners.add(fn);
  return () => {
    listeners.delete(fn);
  };
}

function dispatch(name: string, detail: Record<string, unknown>, cancelable = false): boolean {
  try {
    const ev = new CustomEvent(name, { detail, cancelable });
    window.dispatchEvent(ev);
    return !ev.defaultPrevented;
  } catch {
    return true;
  }
}

// Analytics hook: fires once after every successful SPA navigation. A throw
// inside the hook is ignored.
function notifyNavigation(url: string): void {
  try {
    const hook = (globalThis as any).__krate_onNavigation;
    if (typeof hook === 'function') hook(url);
  } catch {
    /* ignore hook failures */
  }
}

function saveScroll(key: string): void {
  if (!key) return;
  scrollPositions.delete(key);
  if (scrollPositions.size >= SCROLL_HISTORY_MAX) {
    const oldest = scrollPositions.keys().next().value;
    if (oldest !== undefined) scrollPositions.delete(oldest);
  }
  scrollPositions.set(key, window.scrollY || 0);
}

// Prefetch cache

function prefetchTTL(): number {
  const ttl = runtimeConfig().prefetchTTL;
  return typeof ttl === 'number' && ttl >= 0 ? ttl : DEFAULT_PREFETCH_TTL;
}

function cachePut(key: string, doc: CachedDoc): void {
  prefetchCache.delete(key);
  while (prefetchCache.size >= PREFETCH_CACHE_MAX) {
    const oldest = prefetchCache.keys().next().value;
    if (oldest === undefined) break;
    prefetchCache.delete(oldest);
  }
  prefetchCache.set(key, doc);
}

/** Removes and returns a fresh cached document (hits are consumed). */
function cacheTake(key: string): CachedDoc | undefined {
  const doc = prefetchCache.get(key);
  if (!doc) return undefined;
  prefetchCache.delete(key);
  if (now() - doc.at > prefetchTTL()) return undefined;
  return doc;
}

/**
 * Drops prefetched documents: one URL, or every entry when called without an
 * argument. Server actions that revalidate data call this through the
 * `krate:revalidate` event.
 */
export function invalidatePrefetchCache(url?: string): void {
  // A prefetch still in flight started before the data changed: forgetting it
  // keeps its (stale) response out of the cache.
  cacheGen++;
  if (url === undefined) {
    prefetchCache.clear();
    prefetchInflight.clear();
    historyDocs.clear();
    return;
  }
  const key = cacheKey(url);
  const canon = fetchKey(key);
  prefetchCache.delete(key);
  prefetchInflight.delete(key);
  if (canon !== key) {
    prefetchCache.delete(canon);
    prefetchInflight.delete(canon);
  }
  historyDocs.forEach((doc, k) => {
    const dk = cacheKey(doc.url);
    if (dk === key || dk === canon) historyDocs.delete(k);
  });
}

function historyPut(key: string, doc: LoadedDoc): void {
  if (!key) return;
  historyDocs.delete(key);
  while (historyDocs.size >= HISTORY_CACHE_MAX) {
    const oldest = historyDocs.keys().next().value;
    if (oldest === undefined) break;
    historyDocs.delete(oldest);
  }
  historyDocs.set(key, doc);
}

/**
 * The hard-loaded first entry has no document string: fetch it in idle time
 * once the user left it, so going back to it is instant too. A response the
 * server marked no-store is not kept.
 */
function storeInitialDocument(key: string, url: string): void {
  if (savingData()) return;
  const gen = cacheGen;
  const release = watchUnload();
  idle(() => {
    if (historyDocs.has(key) || gen !== cacheGen || unloading) return release();
    fetch(cacheKey(url), { headers: { Accept: 'text/html' }, credentials: 'same-origin', priority: 'low' } as RequestInit)
      .then(async (res) => {
        if (!res.ok || /no-store/i.test(res.headers.get('cache-control') || '')) return;
        const finalUrl = res.url || cacheKey(url);
        if (pathOf(finalUrl) !== pathOf(url)) return;
        const ct = res.headers.get('content-type') || '';
        const html = await res.text();
        if (!(isHTMLType(ct) || (ct === '' && looksLikeHTML(html)))) return;
        if (gen !== cacheGen || historyDocs.has(key) || !initialized) return;
        historyPut(key, { html, url, status: res.status });
      })
      .catch(() => {
        /* back falls back to a normal fetch */
      })
      .finally(release);
  });
}

// True once the page started unloading (a hard navigation is pending). A fetch
// started then fails at once, and WebKit reports it as a page error even when
// the rejection is handled, so the idle copy of the first entry is skipped.
// The beforeunload listener is attached only while that copy is pending: some
// browsers keep a page with one out of the back/forward cache.
let unloading = false;
let unloadWatchers = 0;

function onBeforeUnload(): void {
  unloading = true;
  // A download or a 204 response fires beforeunload but keeps the page.
  setTimeout(() => {
    unloading = false;
  }, 3000);
}

function watchUnload(): () => void {
  if (unloadWatchers++ === 0) window.addEventListener('beforeunload', onBeforeUnload);
  let released = false;
  return () => {
    if (released) return;
    released = true;
    // The release can run from a timer after the document is gone (a test
    // environment torn down, a frame removed), when there is no window.
    if (--unloadWatchers === 0 && typeof window !== 'undefined') window.removeEventListener('beforeunload', onBeforeUnload);
  };
}

function isHTMLType(ct: string): boolean {
  return /text\/html|application\/xhtml\+xml/i.test(ct);
}

function looksLikeHTML(body: string): boolean {
  return /^\s*(<!doctype html|<html|<head|<body)/i.test(body);
}

function prefetchAsset(url: string, as = 'script'): void {
  if (prefetchedAssets.has(url) || prefetchedAssets.size >= PREFETCHED_ASSETS_MAX) return;
  prefetchedAssets.add(url);
  const link = document.createElement('link');
  link.rel = 'prefetch';
  link.as = as;
  link.href = url;
  document.head.appendChild(link);
}

/** Stylesheets of a prefetched document that this document does not have. */
function newStylesheetURLs(doc: Document, baseUrl: string): string[] {
  const have = new Set<string>();
  document.querySelectorAll('link[rel="stylesheet"]').forEach((l) => have.add((l as HTMLLinkElement).href));
  const out: string[] = [];
  doc.querySelectorAll('link[rel="stylesheet"][href]').forEach((l) => {
    try {
      const abs = new URL(l.getAttribute('href')!, baseUrl).href;
      if (!have.has(abs) && !out.includes(abs)) out.push(abs);
    } catch {
      /* ignore */
    }
  });
  return out;
}

/**
 * The scripts this document already has: its script tags, and every resource
 * it fetched, which includes the island modules an earlier client-side
 * navigation imported and that the current head no longer lists.
 */
function loadedAssetURLs(): Set<string> {
  const loaded = new Set<string>(loadedAssets);
  document.querySelectorAll('script[src]').forEach((s) => {
    const src = (s as HTMLScriptElement).src;
    if (src) {
      loaded.add(src);
      rememberAsset(src);
    }
  });
  try {
    for (const e of performance.getEntriesByType('resource')) loaded.add(e.name);
  } catch {
    // No resource timing: the script tags are all we know.
  }
  return loaded;
}

function prefetchPage(url: string): Promise<void> {
  const rawKey = cacheKey(url);
  const key = fetchKey(rawKey);
  const cached = prefetchCache.get(key) || prefetchCache.get(rawKey);
  if (cached && now() - cached.at <= prefetchTTL()) return Promise.resolve();
  const inflight = prefetchInflight.get(key) || prefetchInflight.get(rawKey);
  if (inflight) return inflight;
  const headers: Record<string, string> = { Accept: 'text/html' };
  const kept = keptLayoutHeader(key);
  if (kept) headers['X-Krate-Keep-Layouts'] = kept;
  const p: Promise<void> = fetch(key, { headers, credentials: 'same-origin', priority: 'low' } as RequestInit)
    .then(async (res) => {
      // Only cache successful, same-origin HTML documents.
      if (!res.ok) return;
      const ct = res.headers.get('content-type') || '';
      const finalUrl = res.url || key;
      if (new URL(finalUrl, location.href).origin !== location.origin) return;
      const html = await res.text();
      if (!(isHTMLType(ct) || (ct === '' && looksLikeHTML(html)))) return;
      // Invalidated while in flight: the response is stale.
      if (prefetchInflight.get(key) !== p) return;
      noteSlashRedirect(rawKey, finalUrl);
      // Warm the route's stylesheets and scripts too, so the navigation does
      // not wait on them before the swap. Keep the parsed document so commit
      // does not parse the same HTML string a second time.
      const doc = new DOMParser().parseFromString(html, 'text/html');
      const entry: CachedDoc = { html, url: finalUrl, status: res.status, at: now(), doc };
      cachePut(key, entry);
      const finalKey = cacheKey(finalUrl);
      if (finalKey !== key) cachePut(finalKey, entry);
      for (const sheet of newStylesheetURLs(doc, finalUrl)) prefetchAsset(sheet, 'style');
      for (const asset of pageAssetURLs(doc, finalUrl, loadedAssetURLs())) prefetchAsset(asset);
    })
    .catch(() => {
      // A failed prefetch is retried by the real navigation, which reports
      // errors through krate:navigate-error.
    })
    .finally(() => {
      if (prefetchInflight.get(key) === p) prefetchInflight.delete(key);
    });
  prefetchInflight.set(key, p);
  return p;
}

// Link helpers

export function isLocalLink(a: HTMLAnchorElement): boolean {
  if (a.hasAttribute('data-krate-external') || a.hasAttribute('download')) return false;
  const href = a.getAttribute('href');
  if (!href || href.startsWith('javascript:')) return false;
  let u: URL;
  try {
    u = new URL(href, location.href);
  } catch {
    return false;
  }
  if (u.origin !== location.origin) return false;
  const target = a.getAttribute('target');
  if (target && target !== '_self') return false;
  return true;
}

// Prefetch only links that opted in and did not opt out (prefetch={false}).
function shouldPrefetch(a: HTMLAnchorElement): boolean {
  const v = a.getAttribute('data-prefetch');
  return a.hasAttribute('data-prefetch') && v !== 'false' && v !== '0';
}

/** Most links per page that viewport prefetch will fetch. */
const VIEWPORT_PREFETCH_MAX = 5;
let viewportPrefetched = 0;

/** Whether the connection asks for no speculative traffic (Save-Data, 2g). */
function savingData(): boolean {
  const c = (navigator as any).connection;
  if (!c) return false;
  return c.saveData === true || c.effectiveType === 'slow-2g' || c.effectiveType === '2g';
}

// Viewport prefetch is opt-in: prefetch="viewport" on the link, or the site-wide
// `prefetch: "viewport"` default. Everything else prefetches on intent only.
function wantsViewportPrefetch(a: HTMLAnchorElement): boolean {
  if (!shouldPrefetch(a)) return false;
  const v = a.getAttribute('data-prefetch');
  return v === 'viewport' || (runtimeConfig().prefetch === 'viewport' && v !== 'intent');
}

// Above-the-fold/viewport prefetch is deferred to idle time so it never
// competes with first paint; hover/focus keeps the 200ms intent debounce.
function idle(fn: () => void): void {
  const ric = (window as any).requestIdleCallback;
  if (typeof ric === 'function') ric(fn, { timeout: 1000 });
  else setTimeout(fn, 50);
}

/** The prefetchable link an event targets and its absolute URL. */
function prefetchTarget(e: Event): { a: HTMLAnchorElement; url: string } | null {
  const t = e.target as Element | null;
  if (!t || typeof (t as Element).closest !== 'function') return null;
  const a = t.closest('a[data-prefetch]') as HTMLAnchorElement | null;
  if (!a || !shouldPrefetch(a) || !isLocalLink(a) || savingData()) return null;
  const href = a.getAttribute('href');
  if (!href) return null;
  const url = new URL(href, location.href).href;
  if (pathOf(url) === renderedPath) return null;
  return { a, url };
}

function prefetchHoverHandler(e: Event): void {
  const hit = prefetchTarget(e);
  if (!hit) return;
  const { a, url } = hit;
  const existing = prefetchTimers.get(a);
  if (existing) clearTimeout(existing);
  const timer = setTimeout(() => {
    prefetchTimers.delete(a);
    void prefetchPage(url);
  }, PREFETCH_DELAY);
  prefetchTimers.set(a, timer);
}

// Cancel a pending hover timer when the pointer or focus leaves the link, so
// sweeping across a navigation list does not fire a burst of SSR requests.
function prefetchCancelHandler(e: Event): void {
  const t = e.target as Element | null;
  if (!t || typeof t.closest !== 'function') return;
  const a = t.closest('a[data-prefetch]') as HTMLAnchorElement | null;
  if (!a) return;
  const related = (e as MouseEvent | FocusEvent).relatedTarget as Node | null;
  if (related && a.contains(related)) return;
  const timer = prefetchTimers.get(a);
  if (timer) {
    clearTimeout(timer);
    prefetchTimers.delete(a);
  }
}

// A press (touch, or a pointer about to click) is a stronger signal than a
// hover: prefetch right away, so the click finds the document in flight.
function prefetchPressHandler(e: Event): void {
  if (typeof (e as MouseEvent).button === 'number' && (e as MouseEvent).button !== 0) return;
  const hit = prefetchTarget(e);
  if (!hit) return;
  const existing = prefetchTimers.get(hit.a);
  if (existing) {
    clearTimeout(existing);
    prefetchTimers.delete(hit.a);
  }
  void prefetchPage(hit.url);
}

const PRESS_EVENTS = ['touchstart', typeof PointerEvent === 'function' ? 'pointerdown' : 'mousedown'];

function observePrefetchLinks(): void {
  if (typeof __KRATE_NO_VIEWPORT_PREFETCH__ !== 'undefined') return;
  viewportPrefetched = 0;
  if (!prefetchObserver || savingData()) return;
  document.querySelectorAll('a[data-prefetch]').forEach((a) => {
    if (wantsViewportPrefetch(a as HTMLAnchorElement)) prefetchObserver!.observe(a);
  });
}

function setupPrefetch(): void {
  document.addEventListener('mouseover', prefetchHoverHandler);
  document.addEventListener('focusin', prefetchHoverHandler);
  document.addEventListener('mouseout', prefetchCancelHandler);
  document.addEventListener('focusout', prefetchCancelHandler);
  for (const name of PRESS_EVENTS) document.addEventListener(name, prefetchPressHandler, { passive: true });
  if (typeof __KRATE_NO_VIEWPORT_PREFETCH__ === 'undefined' && typeof IntersectionObserver !== 'undefined') {
    prefetchObserver = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          const a = entry.target as HTMLAnchorElement;
          const href = a.getAttribute('href');
          if (href && isLocalLink(a) && wantsViewportPrefetch(a) && viewportPrefetched < VIEWPORT_PREFETCH_MAX && !savingData()) {
            const url = new URL(href, location.href).href;
            if (pathOf(url) !== renderedPath) {
              viewportPrefetched++;
              idle(() => void prefetchPage(url));
            }
          }
          prefetchObserver!.unobserve(entry.target);
        }
      },
      { rootMargin: '200px' }
    );
    observePrefetchLinks();
  }
}

// Visual transition

/** Whether the user asked the OS/browser for reduced motion. */
function prefersReducedMotion(): boolean {
  if (typeof window !== 'undefined' && window.matchMedia) {
    try {
      return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
    } catch {
      /* ignore */
    }
  }
  return false;
}

/** Whether native View Transitions should wrap the SPA mutation. */
function supportsViewTransitions(): boolean {
  if (typeof __KRATE_NO_VIEW_TRANSITIONS__ !== 'undefined') return false;
  if (runtimeConfig().viewTransitions === false) return false;
  if (prefersReducedMotion()) return false;
  return typeof (document as any).startViewTransition === 'function';
}

function appRoot(doc: Document): HTMLElement {
  return (doc.getElementById('root') || doc.body) as HTMLElement;
}

// While a fetch is in flight the old page stays as it is (visible and
// interactive). A navigation still pending after LOADING_DELAY_MS overlays the
// loading.tsx template, if the page has one, so a fast response never flashes it.
function beginTransition(): void {
  if (typeof __KRATE_NO_LOADING_OVERLAY__ !== 'undefined') return;
  if (loadingTimer !== undefined) clearTimeout(loadingTimer);
  loadingTimer = setTimeout(() => {
    loadingTimer = undefined;
    const tpl = document.querySelector('template[data-krate-loading]') as HTMLTemplateElement | null;
    if (status !== 'loading' || !tpl || !tpl.content || loadingOverlay.length > 0) return;
    // Non-destructive loading UI: overlay the template without wiping the
    // live DOM, so the swap still sees the old tree.
    const frag = tpl.content.cloneNode(true) as DocumentFragment;
    loadingOverlay = Array.from(frag.childNodes);
    document.body.appendChild(frag);
  }, LOADING_DELAY_MS);
}

function endTransition(): void {
  if (typeof __KRATE_NO_LOADING_OVERLAY__ !== 'undefined') return;
  if (loadingTimer !== undefined) {
    clearTimeout(loadingTimer);
    loadingTimer = undefined;
  }
  for (const n of loadingOverlay) {
    if (n.parentNode) n.parentNode.removeChild(n);
  }
  loadingOverlay = [];
}

/**
 * Apply `data-view-transition="name"` to `view-transition-name` (and
 * `data-view-transition-class` to `view-transition-class`). Persistent
 * chrome (navbar/sidebar) keeps its name across mutations so it morphs
 * instead of cross-fading.
 */
function applyViewTransitionNames(root: ParentNode): void {
  if (typeof __KRATE_NO_VIEW_TRANSITIONS__ !== 'undefined') return;
  root.querySelectorAll('[data-view-transition]').forEach((el) => {
    const name = (el as HTMLElement).getAttribute('data-view-transition');
    if (name) (el as HTMLElement).style.viewTransitionName = name;
    // `<ViewTransition default="slow-fade">` selects ::view-transition-*(*.slow-fade).
    const cls = (el as HTMLElement).getAttribute('data-view-transition-class');
    if (cls) (el as HTMLElement).style.setProperty('view-transition-class', cls);
  });
}

// Document reconciliation

/** How long a navigation waits for new stylesheets and scripts before swapping anyway. */
const ASSET_TIMEOUT_MS = 3000;

/** Resolves once link has loaded or failed (listen before inserting it). */
function linkSettled(link: HTMLLinkElement): Promise<void> {
  return new Promise<void>((resolve) => {
    const done = () => {
      link.removeEventListener('load', done);
      link.removeEventListener('error', done);
      resolve();
    };
    link.addEventListener('load', done);
    link.addEventListener('error', done);
  });
}

/** Resolves once every promise settled, or after ASSET_TIMEOUT_MS. */
function settledOrTimeout(pending: Promise<void>[]): Promise<void> {
  if (pending.length === 0) return Promise.resolve();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timeout = new Promise<void>((resolve) => {
    timer = setTimeout(resolve, ASSET_TIMEOUT_MS);
  });
  return Promise.race([Promise.all(pending).then(() => {}), timeout]).then(() => clearTimeout(timer));
}

interface StylesheetPlan {
  /** Resolves once every added stylesheet has loaded, failed or timed out. */
  ready: Promise<void>;
  /** Swap time: activates the added links and removes the stale ones. */
  commit(): void;
  /** Navigation superseded: drop the links added for it. */
  abort(): void;
}

/**
 * Diff stylesheet <link>s by absolute URL (base-path and format safe). New
 * links are inserted at the position they have in the incoming document (before
 * the next kept link), so the cascade order matches a hard load. They load with
 * media="not all" so they do not affect the outgoing page; stale links stay
 * until commit() so the old page keeps its styles while the new ones load.
 */
function prepareStylesheets(doc: Document, baseUrl: string): StylesheetPlan {
  const incoming: string[] = [];
  doc.querySelectorAll('link[rel="stylesheet"]').forEach((s) => {
    const href = s.getAttribute('href');
    if (!href) return;
    const abs = new URL(href, baseUrl).href;
    if (!incoming.includes(abs)) incoming.push(abs);
  });
  const live = new Map<string, HTMLLinkElement>();
  const stale: HTMLLinkElement[] = [];
  document.querySelectorAll('link[rel="stylesheet"]').forEach((l) => {
    const el = l as HTMLLinkElement;
    if (!el.href) return;
    if (incoming.includes(el.href) && !live.has(el.href)) live.set(el.href, el);
    else stale.push(el);
  });
  const added: Array<{ link: HTMLLinkElement; media: string | null }> = [];
  const pending: Promise<void>[] = [];
  let prev: HTMLLinkElement | null = null;
  incoming.forEach((abs, i) => {
    let el = live.get(abs) || null;
    if (!el) {
      const link = document.createElement('link');
      link.rel = 'stylesheet';
      link.href = abs;
      // Listen before insertion so a synchronous settle is not missed.
      pending.push(linkSettled(link));
      added.push({ link, media: link.getAttribute('media') });
      link.media = 'not all';
      if (prev) {
        prev.after(link);
      } else {
        const nextKept = incoming.slice(i + 1).map((h) => live.get(h)).find((l) => !!l);
        if (nextKept) nextKept.before(link);
        else document.head.appendChild(link);
      }
      el = link;
    }
    prev = el;
  });
  return {
    ready: settledOrTimeout(pending),
    commit() {
      for (const { link, media } of added) {
        if (media === null) link.removeAttribute('media');
        else link.setAttribute('media', media);
      }
      stale.forEach((l) => l.remove());
    },
    abort() {
      added.forEach(({ link }) => link.remove());
    },
  };
}

// Document-level <head> tags that change per page and must follow a swap.
const HEAD_SYNC_SEL =
  'meta[name="description"], meta[name="robots"], meta[property^="og:"], meta[name^="twitter:"], link[rel="canonical"], script[type="application/ld+json"]';

function reconcileHeadMeta(doc: Document): void {
  document.head.querySelectorAll(HEAD_SYNC_SEL).forEach((el) => el.remove());
  doc.head.querySelectorAll(HEAD_SYNC_SEL).forEach((el) => {
    document.head.appendChild(document.importNode(el, true));
  });
}

// Attributes of <html> and <body> as the server sent them for the page on
// screen. A swap changes only the attributes that differ between that page and
// the next one, so a runtime change (a theme class set by a script) survives
// navigation.
type DocAttrSnapshot = { html: Record<string, string>; body: Record<string, string> };
let docAttrSnap: DocAttrSnapshot | null = null;

function attrsOf(el: Element | null): Record<string, string> {
  const out: Record<string, string> = {};
  if (el) for (const a of Array.from(el.attributes)) out[a.name] = a.value;
  return out;
}

function docAttrsOf(d: Document): DocAttrSnapshot {
  return { html: attrsOf(d.documentElement), body: attrsOf(d.body) };
}

function reconcileDocAttrs(doc: Document): void {
  const prev = docAttrSnap ?? docAttrsOf(document);
  const next = docAttrsOf(doc);
  const apply = (target: Element | null, before: Record<string, string>, after: Record<string, string>) => {
    if (!target) return;
    for (const name of new Set([...Object.keys(before), ...Object.keys(after)])) {
      if (before[name] === after[name]) continue;
      if (after[name] === undefined) target.removeAttribute(name);
      else target.setAttribute(name, after[name]);
    }
  };
  apply(document.documentElement, prev.html, next.html);
  apply(document.body, prev.body, next.body);
  docAttrSnap = next;
}

interface PendingScript {
  src: string;
  module: boolean;
}

function scriptsToLoad(doc: Document, baseUrl: string): PendingScript[] {
  const keep = new Set<string>();
  document.querySelectorAll('script[src]:not([data-krate-spa])').forEach((s) => keep.add((s as HTMLScriptElement).src));
  const out: PendingScript[] = [];
  const seen = new Set<string>();
  doc.querySelectorAll('script[src]').forEach((s) => {
    const src = s.getAttribute('src');
    if (!src) return;
    const t = (s.getAttribute('type') || '').toLowerCase();
    if (t && t !== 'module' && t !== 'text/javascript' && t !== 'application/javascript') return;
    const abs = resolveSrc(src, baseUrl);
    if (!keep.has(abs) && !seen.has(abs)) {
      seen.add(abs);
      out.push({ src: abs, module: t === 'module' });
    }
  });
  return out;
}

interface ScriptPreload {
  /** Resolves once every preload has loaded, failed or timed out. */
  ready: Promise<void>;
  /** Drops the preload links (the scripts ran, or the navigation was superseded). */
  remove(): void;
}

/**
 * Preloads the incoming page's scripts (and its own modulepreload links) before
 * the swap, so they run from cache right after it instead of leaving the new
 * page un-hydrated while they download. The links request each script the way
 * loadScript does (no crossorigin attribute: a module script fetches in cors
 * mode with same-origin credentials, as modulepreload does; a classic one in
 * no-cors mode, as preload as=script does), so the browser reuses the response.
 */
function preloadScripts(doc: Document, baseUrl: string, scripts: PendingScript[]): ScriptPreload {
  const loaded = loadedAssetURLs();
  const links: HTMLLinkElement[] = [];
  const pending: Promise<void>[] = [];
  const add = (href: string, module: boolean, crossOrigin: string | null, wait: boolean) => {
    if (loaded.has(href)) return;
    loaded.add(href);
    const link = document.createElement('link');
    const rel = module ? 'modulepreload' : 'preload';
    if (link.relList && typeof link.relList.supports === 'function' && !link.relList.supports(rel)) return;
    if (module) link.rel = 'modulepreload';
    else {
      link.rel = 'preload';
      link.as = 'script';
    }
    if (crossOrigin !== null) link.setAttribute('crossorigin', crossOrigin);
    link.href = href;
    // Wait for the page's own scripts so hydration runs immediately after swap,
    // but let document modulepreload hints (island chunks) warm in the background
    // without delaying the HTML swap.
    if (wait) pending.push(linkSettled(link));
    links.push(link);
    document.head.appendChild(link);
  };
  for (const s of scripts) add(s.src, s.module, null, true);
  doc.querySelectorAll('link[rel="modulepreload"][href]').forEach((l) => {
    try {
      add(resolveSrc(l.getAttribute('href')!, baseUrl), true, l.getAttribute('crossorigin'), false);
    } catch {
      /* ignore */
    }
  });
  return {
    ready: settledOrTimeout(pending),
    remove() {
      links.forEach((l) => l.remove());
    },
  };
}

function loadScript(script: PendingScript): Promise<boolean> {
  return new Promise((resolve) => {
    const s = document.createElement('script');
    s.src = script.src;
    if (script.module) s.type = 'module';
    // Classic scripts run in document order, as on a full load: a shared
    // component chunk must register before the page script that calls it.
    else s.async = false;
    // Only page scripts are disposable across navigations; the shared runtime
    // and component chunks stay in place.
    if (!PERSISTENT_SCRIPT_RE.test(script.src)) s.setAttribute('data-krate-spa', '');
    s.onload = () => {
      rememberAsset(script.src);
      resolve(true);
    };
    s.onerror = () => resolve(false);
    document.body.appendChild(s);
  });
}

// Inline boot scripts (data-krate-boot: the CSS ARIA enhancer and the :has()
// shim) are emitted into the page that needs them. A soft navigation parses
// but never runs inline scripts, so each distinct one runs here, once.
const bootRan = new Set<string>();

function runBootScripts(root: ParentNode): void {
  root.querySelectorAll('script[data-krate-boot]').forEach((s) => {
    const code = s.textContent || '';
    if (!code || bootRan.has(code)) return;
    bootRan.add(code);
    const el = document.createElement('script');
    el.text = code;
    document.head.appendChild(el);
    el.remove();
  });
}

// Scroll, focus, announcements

function hashTarget(hash: string): Element | null {
  if (!hash || hash === '#') return null;
  let id = hash.slice(1);
  try {
    id = decodeURIComponent(id);
  } catch {
    /* keep raw */
  }
  return document.getElementById(id) || document.getElementsByName(id)[0] || null;
}

/**
 * A smooth scroll library that owns the page scroll (@krate/scroll) sets
 * `globalThis.__krate_scroller`; the router scrolls through it so its
 * animation state follows, and scrolls natively when none is set.
 */
interface PageScroller {
  scrollTo(target: number | Element, reason: 'restore' | 'top' | 'hash'): void;
  resize(): void;
}

function pageScroller(): PageScroller | undefined {
  const s = (globalThis as any).__krate_scroller;
  return s && typeof s.scrollTo === 'function' ? s : undefined;
}

function scrollPage(y: number, reason: 'restore' | 'top'): void {
  const s = pageScroller();
  if (s) s.scrollTo(y, reason);
  else window.scrollTo(0, y);
}

// Moves the focus to the target of a fragment. One that takes no focus gets a
// tabindex until the focus leaves it. The method comes from the prototype: a
// control named "focus" hides that of its form.
function focusTarget(el: Element): void {
  const focus = () => (el instanceof HTMLElement ? HTMLElement.prototype : (el as HTMLElement)).focus?.call(el as HTMLElement, { preventScroll: true });
  focus();
  if (document.activeElement === el || el.hasAttribute('tabindex')) return;
  el.setAttribute('tabindex', '-1');
  el.addEventListener('blur', () => el.removeAttribute('tabindex'), { once: true });
  focus();
}

function scrollToHash(hash: string, focus = true): boolean {
  const el = hashTarget(hash);
  if (!el) return false;
  try {
    const s = pageScroller();
    if (s) s.scrollTo(el, 'hash');
    else el.scrollIntoView({ block: 'start' });
    if (focus) focusTarget(el);
  } catch {
    /* ignore */
  }
  return true;
}

function applyScroll(url: string, req: NavRequest): void {
  // The new page has rendered: the scroller measures it before scrolling.
  pageScroller()?.resize();
  if (req.kind === 'pop') {
    const saved = req.restoreKey ? scrollPositions.get(req.restoreKey) : undefined;
    if (saved !== undefined) {
      scrollPage(saved, 'restore');
      return;
    }
  }
  const hash = new URL(url, location.href).hash;
  if (scrollToHash(hash, req.kind !== 'refresh')) return;
  if (req.scroll && req.kind !== 'refresh') scrollPage(0, 'top');
}

let focusedRoot: HTMLElement | null = null;

interface FocusMark {
  id: string;
  sig: string;
  index: number;
  start: number | null;
  end: number | null;
}

// Attributes that tell a focused control apart from its siblings, in addition
// to its tag, when it has no id.
const FOCUS_SIG_ATTRS = ['name', 'type', 'role', 'aria-label', 'placeholder', 'data-testid', 'data-slot', 'href'];

function focusSignature(el: Element): string {
  let s = el.tagName;
  for (const a of FOCUS_SIG_ATTRS) {
    const v = el.getAttribute(a);
    if (v !== null) s += '\u0000' + a + '=' + v;
  }
  return s;
}

function sameSignature(root: Element, sig: string, tag: string): Element[] {
  return Array.from(root.getElementsByTagName(tag)).filter((e) => focusSignature(e) === sig);
}

/** Whether the swap of plan replaces el (it sits in the swapped region or a swapped slot). */
function replacedBySwap(el: Node, root: Element, plan: SwapPlan): boolean {
  if (!root.contains(el)) return false;
  if (!plan.region) return true;
  const within = (pair: [Node, Node]) =>
    !!(pair[0].compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) &&
    !!(pair[1].compareDocumentPosition(el) & Node.DOCUMENT_POSITION_PRECEDING);
  return within(plan.region.live) || plan.slots.some((sl) => within(sl.live));
}

function captureFocus(root: Element, plan: SwapPlan): FocusMark | null {
  const el = document.activeElement;
  if (!el || el === document.body || el === root || !replacedBySwap(el, root, plan)) return null;
  const sig = focusSignature(el);
  const field = el as HTMLInputElement;
  let start: number | null = null;
  let end: number | null = null;
  try {
    start = typeof field.selectionStart === 'number' ? field.selectionStart : null;
    end = typeof field.selectionEnd === 'number' ? field.selectionEnd : null;
  } catch {
    /* input types without a selection */
  }
  return { id: el.id, sig, index: sameSignature(root, sig, el.tagName).indexOf(el), start, end };
}

function hasFocusWithin(root: Element): boolean {
  const a = document.activeElement;
  return !!a && a !== document.body && a !== root && root.contains(a);
}

function restoreFocus(root: Element, mark: FocusMark): void {
  const tag = mark.sig.split('\u0000')[0];
  let el: Element | null = mark.id ? document.getElementById(mark.id) : null;
  if (!el || !root.contains(el)) el = sameSignature(root, mark.sig, tag)[mark.index] ?? null;
  if (!el || typeof (el as HTMLElement).focus !== 'function') return;
  try {
    (el as HTMLElement).focus({ preventScroll: true });
    const field = el as HTMLInputElement;
    if (mark.start !== null && mark.end !== null && document.activeElement === el && typeof field.setSelectionRange === 'function') {
      const n = field.value.length;
      field.setSelectionRange(Math.min(mark.start, n), Math.min(mark.end, n));
    }
  } catch {
    /* ignore */
  }
}

/** Move focus to the content root after navigation (a11y). */
function focusContent(): void {
  const active = document.activeElement as HTMLElement | null;
  // Focus inside a persisted region (e.g. a search box in a layout) stays put.
  if (active && active !== document.body && active.isConnected && active !== focusedRoot) return;
  const root = appRoot(document);
  if (!root.hasAttribute('tabindex')) {
    root.setAttribute('tabindex', '-1');
    focusedRoot = root;
    root.addEventListener(
      'blur',
      () => {
        if (focusedRoot === root) {
          root.removeAttribute('tabindex');
          focusedRoot = null;
        }
      },
      { once: true }
    );
  }
  try {
    root.focus({ preventScroll: true });
  } catch {
    /* ignore */
  }
}

const ANNOUNCER_ID = '__krate-route-announcer';

function announce(): void {
  let el = document.getElementById(ANNOUNCER_ID);
  if (!el) {
    el = document.createElement('div');
    el.id = ANNOUNCER_ID;
    el.setAttribute('aria-live', 'assertive');
    el.setAttribute('aria-atomic', 'true');
    el.setAttribute('role', 'status');
    el.setAttribute(
      'style',
      'position:absolute;width:1px;height:1px;padding:0;margin:-1px;overflow:hidden;clip:rect(0,0,0,0);white-space:nowrap;border:0'
    );
    document.body.appendChild(el);
  }
  const h1 = appRoot(document).querySelector('h1');
  const text = document.title || (h1 && h1.textContent ? h1.textContent.trim() : '') || stripBase(location.pathname);
  el.textContent = text;
}

/**
 * Marks links matching the current route. An exact match gets
 * aria-current="page" and data-krate-active="exact"; a link to an ancestor
 * segment ("/docs" while on "/docs/intro", but never "/docs-old") gets
 * data-krate-active="segment" so navigation sections can be styled.
 */
function updateActiveLinks(): void {
  const path = normPath(stripBase(location.pathname));
  document.querySelectorAll('a[data-krate-link]').forEach((a) => {
    const href = a.getAttribute('href');
    let target = '';
    try {
      target = href ? normPath(stripBase(new URL(href, location.href).pathname)) : '';
    } catch {
      target = '';
    }
    let active = '';
    if (target && target === path) active = 'exact';
    else if (target && target !== '/' && path.startsWith(target + '/')) active = 'segment';
    if (active === 'exact') a.setAttribute('aria-current', 'page');
    else a.removeAttribute('aria-current');
    if (active) a.setAttribute('data-krate-active', active);
    else a.removeAttribute('data-krate-active');
  });
}

// Navigation

interface LoadedDoc {
  html: string;
  url: string;
  status: number;
  doc?: Document;
}

type LoadResult = { ok: true; doc: LoadedDoc } | { ok: false; hard: string } | { ok: false; aborted: true };

function fetchErrorPage(path: string): Promise<string | null> {
  const url = basePath() + path;
  if (errorPageCache.has(url)) return Promise.resolve(errorPageCache.get(url) ?? null);
  return fetch(url, { headers: { Accept: 'text/html' }, credentials: 'same-origin' })
    .then(async (res) => {
      const html = res.ok ? await res.text() : null;
      const out = html && looksLikeHTML(html) ? html : null;
      errorPageCache.set(url, out);
      return out;
    })
    .catch(() => null);
}

/** The stored document of the history entry a back/forward step restores. */
function historyHit(req: NavRequest): LoadedDoc | undefined {
  if (req.kind !== 'pop' || !req.restoreKey || req.bypassCache) return undefined;
  const doc = historyDocs.get(req.restoreKey);
  return doc && pathOf(doc.url) === pathOf(req.url) ? doc : undefined;
}

function awaitOrAbort(p: Promise<void>, signal: AbortSignal): Promise<void> {
  if (signal.aborted) return Promise.resolve();
  return new Promise<void>((resolve) => {
    const done = () => {
      signal.removeEventListener('abort', done);
      resolve();
    };
    signal.addEventListener('abort', done, { once: true });
    p.then(done, done);
  });
}

async function loadDocument(req: NavRequest, signal: AbortSignal): Promise<LoadResult> {
  const rawKey = cacheKey(req.url);
  const key = fetchKey(rawKey);
  const stored = historyHit(req);
  if (stored) return { ok: true, doc: { html: stored.html, url: req.url, status: stored.status } };
  if (!req.bypassCache) {
    const inflight = prefetchInflight.get(key) || prefetchInflight.get(rawKey);
    if (inflight) await awaitOrAbort(inflight, signal);
    if (signal.aborted) return { ok: false, aborted: true };
    const hit = cacheTake(key) || (key !== rawKey ? cacheTake(rawKey) : undefined);
    if (hit) {
      // Remove the alias key too so a consumed prefetch is not returned twice.
      const finalKey = cacheKey(hit.url);
      if (finalKey !== key) prefetchCache.delete(finalKey);
      if (rawKey !== key) prefetchCache.delete(rawKey);
      // The prefetch fetched the URL without its fragment: keep the one the
      // link asked for, so `/docs/page#section` still scrolls to the section.
      const hash = new URL(req.url, location.href).hash;
      const target = hash && !new URL(hit.url, location.href).hash ? hit.url + hash : hit.url;
      return { ok: true, doc: { html: hit.html, url: target, status: hit.status, doc: hit.doc } };
    }
  }
  // Only a document that has to come from the network can show the loading
  // UI: a prefetched one (even one still in flight, awaited above) or a stored
  // history entry is nearly there.
  beginTransition();
  let res: Response;
  try {
    const headers: Record<string, string> = { Accept: 'text/html' };
    if (req.kind !== 'refresh') {
      const kept = keptLayoutHeader(key);
      if (kept) headers['X-Krate-Keep-Layouts'] = kept;
    }
    res = await fetch(key, {
      headers,
      credentials: 'same-origin',
      signal,
      cache: req.bypassCache ? 'no-cache' : 'default',
      priority: 'high',
    } as RequestInit);
  } catch (err) {
    if ((err as any)?.name === 'AbortError' || signal.aborted) return { ok: false, aborted: true };
    // Network failure: apps can cancel the hard-reload fallback (e.g. to show
    // an offline banner) by calling preventDefault on the event.
    const proceed = dispatch('krate:navigate-error', { url: req.url, status: 0, error: err }, true);
    if (!proceed) return { ok: false, aborted: true };
    return { ok: false, hard: req.url };
  }
  const finalUrl = res.url || key;
  if (new URL(finalUrl, location.href).origin !== location.origin) {
    return { ok: false, hard: finalUrl };
  }
  noteSlashRedirect(rawKey, finalUrl);
  const ct = res.headers.get('content-type') || '';
  let body = '';
  try {
    body = await res.text();
  } catch (err) {
    if ((err as any)?.name === 'AbortError' || signal.aborted) return { ok: false, aborted: true };
    body = '';
  }
  if (signal.aborted) return { ok: false, aborted: true };
  const html = isHTMLType(ct) || (ct === '' && looksLikeHTML(body));
  // Preserve the hash of the requested URL across redirects.
  const hash = new URL(req.url, location.href).hash;
  const target = hash && !new URL(finalUrl).hash ? finalUrl + hash : finalUrl;
  if (res.ok) {
    // A non-HTML response (file download, JSON, PDF) is not a page: let the
    // browser handle it.
    if (!html) return { ok: false, hard: target };
    return { ok: true, doc: { html: body, url: target, status: res.status } };
  }
  dispatch('krate:navigate-error', { url: req.url, status: res.status });
  // The server rendered an error document for this URL: show it in place.
  if (html && looksLikeHTML(body)) return { ok: true, doc: { html: body, url: target, status: res.status } };
  let fallback: string | null = null;
  if (res.status === 404 || res.status === 410) fallback = await fetchErrorPage('/404.html');
  else if (res.status >= 500) fallback = await fetchErrorPage('/500.html');
  if (signal.aborted) return { ok: false, aborted: true };
  if (fallback) return { ok: true, doc: { html: fallback, url: target, status: res.status } };
  // Other statuses (401, 403, 429, ...) without an HTML body: the browser
  // shows the real response.
  return { ok: false, hard: target };
}

async function runNavigation(req: NavRequest): Promise<void> {
  const from = location.href;
  if (req.kind !== 'pop') {
    const proceed = dispatch('krate:navigate-start', { url: req.url, from, kind: req.kind }, true);
    if (!proceed) return;
  } else {
    dispatch('krate:navigate-start', { url: req.url, from, kind: req.kind });
  }

  const seq = ++navSeq;
  if (pendingAbort) pendingAbort.abort();
  const ctrl = new AbortController();
  pendingAbort = ctrl;
  setStatus('loading');

  let result: LoadResult;
  try {
    result = await loadDocument(req, ctrl.signal);
  } finally {
    if (pendingAbort === ctrl) pendingAbort = undefined;
  }
  if (seq !== navSeq) return; // superseded by a newer navigation
  if (!result.ok) {
    endTransition();
    setStatus('idle');
    if ('hard' in result) hardNavigate(result.hard, req.kind === 'replace' || req.kind === 'refresh');
    return;
  }
  await commitDocument(result.doc, req, seq);
}

/** The build a document belongs to: the compiler's krate-build meta ("" in dev). */
function buildOf(doc: Document): string {
  const meta = doc.querySelector('meta[name="krate-build"]');
  return (meta && meta.getAttribute('content')) || '';
}

/** The build of the page that started the router. */
let loadedBuild: string | undefined;

async function commitDocument(loaded: LoadedDoc, req: NavRequest, seq: number): Promise<void> {
  const doc = loaded.doc || new DOMParser().parseFromString(loaded.html, 'text/html');
  const url = loaded.url;
  // A document of another build (a deploy since this page loaded) brings that
  // build's islands and page scripts. Next to the modules already running (a
  // kept layout island), every module they share would exist twice, such as
  // a React context its provider and consumers then disagree on. Load it with a
  // full navigation, as Next.js does when its build id changes.
  if (loadedBuild === undefined) loadedBuild = buildOf(document);
  const build = buildOf(doc);
  if (loadedBuild && build && build !== loadedBuild) {
    endTransition();
    setStatus('idle');
    hardNavigate(url, req.kind !== 'push');
    return;
  }
  const newRoot = appRoot(doc);
  const oldRoot = appRoot(document);

  // Load the incoming stylesheets before swapping so the new page (and kept
  // layouts whose rules live in the per-page sheet) never renders unstyled,
  // and its scripts so it hydrates as soon as it appears.
  const sheets = prepareStylesheets(doc, url);
  const preload = preloadScripts(doc, url, scriptsToLoad(doc, url));
  await Promise.all([sheets.ready, preload.ready]);
  if (seq !== navSeq) {
    sheets.abort();
    preload.remove();
    return;
  }

  // Save the position of the entry we are leaving (pop saves in the handler).
  // The old page stayed scrollable while the new one loaded.
  const leaving = currentKey;
  const leavingUrl = location.href;
  if (req.kind === 'push') saveScroll(currentKey);

  const newChain = readRouteChain(doc);
  const plan = planSwap(currentChain, newChain, location.href, url, doc);

  // A navigation that stays on the page (a query change, router.refresh())
  // keeps the page's islands mounted and their DOM in place; a control
  // focused in one of them keeps the focus. When the swap replaces the focused
  // element, focus moves to the same element in the new DOM.
  // Compared with the document on screen: on back/forward the location
  // already shows the target URL.
  const samePage = pathOf(url).split('?')[0] === docPath.split('?')[0];
  let focusMark: FocusMark | null = null;
  let focused: HTMLElement | null = null;
  let islandJobs: Promise<unknown>[] = [];

  const mutate = () => {
    if (samePage) focusMark = captureFocus(oldRoot, plan);
    const active = document.activeElement as HTMLElement | null;
    focused = active && active !== document.body && oldRoot.contains(active) ? active : null;
    const sel = focused ? selectionOf(focused) : null;
    const title = doc.querySelector('title');
    if (title) document.title = title.textContent || '';
    const g = globalThis as any;
    if (plan.keep.length > 0 && typeof g.krateDisposeExcept === 'function') g.krateDisposeExcept(plan.keep);
    else if (typeof g.disposeAll === 'function') g.disposeAll();
    // Islands in the new markup that are mounted already stay mounted; a
    // navigation to another page keeps only those with the same props.
    const opts = { sameProps: !samePage };
    // Imported into one fragment, so the nodes keep their siblings (an
    // island's open and close comments find each other).
    const imported = (nodes: Node[]) => {
      const f = document.createDocumentFragment();
      for (const n of nodes) f.appendChild(document.importNode(n, true));
      return Array.from(f.childNodes);
    };
    if (plan.region) {
      // Only the deepest boundary that differs is replaced; the kept layouts'
      // DOM (and its state, focus and scroll containers) stays in place.
      const { live, next } = plan.region;
      islandJobs = swapNodes(live[0].parentNode!, live[0], live[1], imported(between(next[0], next[1])), opts);
      for (const sl of plan.slots) {
        islandJobs.push(...swapNodes(sl.live[0].parentNode!, sl.live[0], sl.live[1], imported(between(sl.next[0], sl.next[1])), opts));
      }
      syncLoadingTemplate(oldRoot, newRoot);
    } else {
      islandJobs = swapNodes(oldRoot, null, null, imported(Array.from(newRoot.childNodes)), opts);
    }
    currentChain = plan.chain;
    // Detached slot content of earlier intercepts belonged to the old page.
    interceptSnapshots.forEach((snap) => unmountIslands(snap.nodes));
    interceptSnapshots.clear();
    sheets.commit();
    reconcileHeadMeta(doc);
    reconcileDocAttrs(doc);
    applyViewTransitionNames(document);
    if (focused && focused.isConnected) {
      // The focused element was kept: it keeps the focus (and its selection)
      // even when it had to move.
      if (document.activeElement !== focused) refocus(focused, sel);
      focusMark = null;
    } else if (focusMark) restoreFocus(oldRoot, focusMark);
  };

  // A View Transition cross-fades a change of page; a refresh or a query
  // change on the same page (a search box, a revalidation) swaps in place.
  await runMutation(mutate, req.kind !== 'refresh' && !samePage);
  if (seq !== navSeq) {
    preload.remove();
    return;
  }
  endTransition();

  // History: the DOM now shows the new route, so the URL follows it before
  // any page script runs.
  if (req.kind === 'push') {
    currentKey = newKey();
    history.pushState(historyEntry(currentKey, req.state), '', url);
  } else if (req.kind === 'replace') {
    scrollPositions.delete(currentKey);
    historyDocs.delete(currentKey);
    currentKey = newKey();
    history.replaceState(historyEntry(currentKey, req.state), '', url);
  } else if (req.kind === 'refresh') {
    if (url !== location.href) history.replaceState(history.state, '', url);
  } else if (req.restoreKey) {
    currentKey = req.restoreKey;
  }
  if (loaded.status >= 200 && loaded.status < 300) historyPut(currentKey, { html: loaded.html, url: location.href, status: loaded.status });
  if (req.kind === 'push' && leaving && leaving === initialKey) {
    initialKey = '';
    storeInitialDocument(leaving, leavingUrl);
  } else if (req.kind === 'replace' && leaving === initialKey) {
    initialKey = '';
  }
  renderedPath = pathOf(location.href);
  docPath = renderedPath;
  syncParams(doc);
  syncErrorData(doc);

  applyScroll(url, req);
  if (req.kind !== 'pop' && req.kind !== 'refresh') focusContent();
  if (req.kind !== 'refresh') announce();
  updateActiveLinks();
  dispatch('krate:navigate', { url: location.href, status: loaded.status });
  notifyNavigation(location.href);
  setStatus('idle');

  // Page scripts re-run against the new DOM; the hydration code of kept
  // layouts is skipped (krateEnterScope) because their bindings are live.
  document.querySelectorAll('script[data-krate-spa]').forEach((s) => s.remove());
  runBootScripts(doc);
  const srcs = scriptsToLoad(doc, url);
  keepScopes(plan.skip);
  const results = await Promise.all(srcs.map(loadScript));
  keepScopes([]);
  preload.remove();
  if (seq !== navSeq) return;
  if (results.some((ok) => !ok)) {
    // A page chunk failed to load: the route would stay half-mounted, so do a
    // full load of the document instead (loudly, through the error event).
    dispatch('krate:navigate-error', { url: location.href, status: loaded.status, error: 'script-load' });
    hardNavigate(location.href, true);
    return;
  }
  refreshPageBindings();
  dispatch('krate:navigate-end', { url: location.href, status: loaded.status });
  // An island that rendered its element anew while mounting took the focus
  // with it; look the element up again once the islands mounted.
  const mark = focusMark as FocusMark | null;
  if (mark && !hasFocusWithin(oldRoot)) {
    await islandsSettled(islandJobs);
    if (seq === navSeq && !hasFocusWithin(oldRoot)) restoreFocus(oldRoot, mark);
  }
}

interface IslandSwap {
  swap(parent: Node, start: Node | null, end: Node | null, nodes: Node[], opts: SwapOptions): Promise<unknown>[];
  unmount(nodes: ArrayLike<Node>): void;
}

/** The island-preserving swap (island-swap.ts), which the island loader chunk installs on pages with islands. */
function islandSwap(): IslandSwap | null {
  const s = (globalThis as any).__krateIslandSwap;
  return s && typeof s.swap === 'function' && typeof s.unmount === 'function' ? s : null;
}

/**
 * Replaces the children of parent between start and end (all of them when
 * both are null) with nodes, keeping the page's mounted islands when the page
 * has any.
 */
function swapNodes(parent: Node, start: Node | null, end: Node | null, nodes: Node[], opts: SwapOptions): Promise<unknown>[] {
  const s = islandSwap();
  if (s) return s.swap(parent, start, end, nodes, opts);
  if (start && end) {
    clearBetween(start, end);
    for (const n of nodes) parent.insertBefore(n, end);
  } else (parent as Element).replaceChildren(...nodes);
  return [];
}

function unmountIslands(nodes: ArrayLike<Node>): void {
  const s = islandSwap();
  if (s) s.unmount(nodes);
}

/** Waits (at most a few seconds) for the islands the island loader is mounting and for island updates. */
function islandsSettled(jobs: Promise<unknown>[]): Promise<unknown> {
  const ready = (globalThis as any).__krateIslandsReady;
  const all = Promise.all([...jobs, ready && typeof ready.then === 'function' ? ready : null]);
  return Promise.race([all, new Promise((r) => setTimeout(r, 3000))]);
}

function selectionOf(el: Element): [number, number] | null {
  const field = el as HTMLInputElement;
  try {
    return typeof field.selectionStart === 'number' && typeof field.selectionEnd === 'number' ? [field.selectionStart, field.selectionEnd] : null;
  } catch {
    return null;
  }
}

function refocus(el: HTMLElement, sel: [number, number] | null): void {
  try {
    el.focus({ preventScroll: true });
    if (sel && document.activeElement === el && typeof (el as HTMLInputElement).setSelectionRange === 'function') {
      (el as HTMLInputElement).setSelectionRange(sel[0], sel[1]);
    }
  } catch {
    /* ignore */
  }
}

/**
 * Runs the DOM mutation, inside a View Transition when supported. Resolves
 * once the mutation has been applied (the transition's update callback has
 * run), so callers can touch the new DOM, history and focus afterwards.
 */
function runMutation(mutate: () => void, animate = true): Promise<void> {
  if (typeof __KRATE_NO_VIEW_TRANSITIONS__ !== 'undefined' || !animate || !supportsViewTransitions()) {
    mutate();
    return Promise.resolve();
  }
  let ran = false;
  const once = () => {
    if (ran) return;
    ran = true;
    mutate();
  };
  try {
    const vt = (document as any).startViewTransition(once);
    if (vt && vt.finished && typeof vt.finished.catch === 'function') vt.finished.catch(() => {});
    // A newer navigation skips this transition; ready then rejects with
    // "Transition was skipped", which would otherwise surface as an unhandled
    // rejection on the page.
    if (vt && vt.ready && typeof vt.ready.catch === 'function') vt.ready.catch(() => {});
    const done: Promise<unknown> | undefined = vt && vt.updateCallbackDone;
    if (done && typeof done.then === 'function') {
      return done.then(
        () => once(),
        () => once()
      );
    }
  } catch {
    /* fall through */
  }
  once();
  return Promise.resolve();
}

// Layout persistence

/** One layout/template boundary of a page (emitted by the compiler as #__krate_route). */
interface ChainEntry {
  id: string;
  /** "layout", "template" or "error" (a segment's error boundary). */
  k: string;
  /** URL segments covered by the boundary's directory (-1: the rest). */
  d: number;
  /** Whether the layout can stay mounted across a soft navigation. */
  p: boolean;
  why?: string;
  f?: string;
  /** Parallel-route slots rendered by the layout. */
  s?: SlotInfo[];
}

/** One parallel-route slot of a layout (see the compiler's routeSlotInfo). */
interface SlotInfo {
  n: string;
  key: string;
  /** Route scope of the content currently in the slot. */
  scope: string;
  /** "page" (matched slot page), "default" (default.tsx) or "intercept". */
  src: string;
  /** URL patterns (no leading slash) the slot intercepts on soft navigation. */
  i?: string[];
}

let currentChain: ChainEntry[] = [];

function readRouteChain(doc: Document): ChainEntry[] {
  const el = doc.getElementById('__krate_route');
  if (!el) return [];
  try {
    const info = JSON.parse(el.textContent || '{}');
    return Array.isArray(info.chain) ? (info.chain as ChainEntry[]) : [];
  } catch {
    devWarn('unreadable #__krate_route route info; layouts will be remounted');
    return [];
  }
}

function segmentKey(url: string, depth: number): string {
  const segs = stripBase(new URL(url, location.href).pathname).split('/').filter(Boolean);
  return (depth < 0 ? segs : segs.slice(0, depth)).join('/');
}

/**
 * Comma-separated IDs of currently mounted persistable layouts whose URL
 * segment prefix matches targetUrl, sent via X-Krate-Keep-Layouts so SSR
 * servers can skip re-rendering regions that live solely in kept layouts.
 */
function keptLayoutHeader(targetUrl: string): string {
  if (currentChain.length === 0) return '';
  const ids: string[] = [];
  for (const entry of currentChain) {
    if (entry.k !== 'layout' || !entry.p) break;
    if (segmentKey(location.href, entry.d) !== segmentKey(targetUrl, entry.d)) break;
    ids.push(entry.id);
  }
  return ids.join(',');
}

/** Finds the <!--kl:ID--> ... <!--/kl:ID--> (or ks: slot) sibling pair under root. */
function findBoundary(root: Node, id: string, kind = 'kl:'): [Comment, Comment] | null {
  const doc = root.ownerDocument || (root as Document);
  const walker = doc.createTreeWalker(root, 128 /* NodeFilter.SHOW_COMMENT */);
  const open = kind + id;
  const close = '/' + kind + id;
  while (walker.nextNode()) {
    const c = walker.currentNode as Comment;
    if (c.nodeValue !== open) continue;
    for (let n = c.nextSibling; n; n = n.nextSibling) {
      if (n.nodeType === 8 && n.nodeValue === close) return [c, n as Comment];
    }
    return null;
  }
  return null;
}

function between(start: Node, end: Node): Node[] {
  const out: Node[] = [];
  for (let n = start.nextSibling; n && n !== end; n = n.nextSibling) out.push(n);
  return out;
}

function clearBetween(start: Node, end: Node): void {
  const dispose = (globalThis as any).disposeNode;
  unmountIslands(between(start, end));
  for (const n of between(start, end)) {
    n.parentNode!.removeChild(n);
    if (typeof dispose === 'function') dispose(n);
  }
}

function syncLoadingTemplate(liveRoot: Element, nextRoot: Element): void {
  if (typeof __KRATE_NO_LOADING_OVERLAY__ !== 'undefined') return;
  const sel = ':scope > template[data-krate-loading]';
  liveRoot.querySelectorAll(sel).forEach((t) => t.remove());
  nextRoot.querySelectorAll(sel).forEach((t) => liveRoot.appendChild(document.importNode(t, true)));
}

function keepScopes(ids: string[]): void {
  const fn = (globalThis as any).krateKeepScopes;
  if (typeof fn === 'function') fn(ids);
}

interface SwapPlan {
  /** Route scopes (layouts, kept slot content) that stay mounted. */
  keep: string[];
  /** Route scopes whose hydration code the new page script must skip. */
  skip: string[];
  /** Live and incoming marker pairs of the region to replace; null swaps #root. */
  region: { live: [Comment, Comment]; next: [Comment, Comment] } | null;
  /** Slots of kept layouts whose content is replaced. */
  slots: Array<{ live: [Comment, Comment]; next: [Comment, Comment] }>;
  /** Route chain describing the DOM after the swap. */
  chain: ChainEntry[];
}

/**
 * Compares the layout chains of the current and next documents. The longest
 * common prefix of persistable layouts (same file, same URL segments) stays
 * mounted, and only the children region of the deepest kept layout is
 * replaced. Templates always end the prefix, so they remount on every
 * navigation through them. A shared layout that cannot be kept is reported
 * in dev (never silently). Slots of kept layouts are swapped when the new
 * route has a matching slot page and otherwise keep their content (a soft
 * navigation never resets a slot to its default).
 */
function boundaryFailed(scope: string): boolean {
  const fn = (globalThis as any).krateScopeFailed;
  return typeof fn === 'function' && !!fn(scope);
}

function planSwap(oldChain: ChainEntry[], newChain: ChainEntry[], fromUrl: string, toUrl: string, doc: Document): SwapPlan {
  const full: SwapPlan = { keep: [], skip: [], region: null, slots: [], chain: newChain };
  let k = 0;
  while (k < oldChain.length && k < newChain.length) {
    const a = oldChain[k];
    const b = newChain[k];
    if (a.id !== b.id || a.k !== b.k || (a.k !== 'layout' && a.k !== 'error')) break;
    if (segmentKey(fromUrl, a.d) !== segmentKey(toUrl, b.d)) break;
    // A segment's error boundary stays mounted while it shows the page, so the
    // layouts below it keep their state; one that caught an error is replaced.
    if (a.k === 'error' && boundaryFailed(a.id)) break;
    if (!a.p || !b.p) {
      devWarn(`layout ${b.f || b.id} is remounted on this navigation: ${b.why || a.why || 'not persistable'}`);
      break;
    }
    k++;
  }
  if (k === 0) return full;
  if (typeof (globalThis as any).krateDisposeExcept !== 'function') {
    devWarn('the runtime has no krateDisposeExcept; layouts are remounted');
    return full;
  }
  const id = newChain[k - 1].id;
  const live = findBoundary(appRoot(document), id);
  const next = findBoundary(appRoot(doc), id);
  if (!live || !next) {
    devWarn(`layout ${newChain[k - 1].f || id} boundary markers are missing; the whole page is swapped`);
    return full;
  }
  const keep = oldChain.slice(0, k).map((e) => e.id);
  const skip = keep.slice();
  const slots: SwapPlan['slots'] = [];
  const chain = newChain.slice();
  for (let j = 0; j < k; j++) {
    const oldSlots = oldChain[j].s || [];
    const merged: SlotInfo[] = [];
    for (const ns of newChain[j].s || []) {
      const os = oldSlots.find((x) => x.key === ns.key);
      const liveSlot = findBoundary(appRoot(document), ns.key, 'ks:');
      const nextSlot = findBoundary(appRoot(doc), ns.key, 'ks:');
      if (os && liveSlot && (ns.src !== 'page' || !nextSlot)) {
        // No matching slot page for the new URL: the slot keeps its content.
        keep.push(os.scope);
        skip.push(os.scope, ns.scope);
        merged.push({ ...ns, scope: os.scope, src: os.src });
        continue;
      }
      if (liveSlot && nextSlot) {
        slots.push({ live: liveSlot, next: nextSlot });
        merged.push(ns);
        continue;
      }
      devWarn(`slot @${ns.n} markers are missing; the whole page is swapped`);
      return full;
    }
    chain[j] = { ...newChain[j], s: merged };
  }
  return { keep, skip, region: { live, next }, slots, chain };
}

// Intercepting routes

interface InterceptHit {
  entry: ChainEntry;
  slot: SlotInfo;
  /** URL path without base path and surrounding slashes. */
  path: string;
}

/** Detached slot content an intercept replaced, restored on back. */
interface SlotSnapshot {
  key: string;
  nodes: Node[];
  slot: SlotInfo;
  /** pathname+search of the page the intercept was opened from. */
  path: string;
}

const interceptSnapshots = new Map<string, SlotSnapshot>();
/** pathname+search of the last full document (the children route). */
let docPath = '';

type JSSeg = { kind: number; text: string };

function parsePattern(pattern: string): JSSeg[] {
  const t = pattern.replace(/^\/+|\/+$/g, '');
  if (!t) return [];
  return t.split('/').map((p) => {
    if (p.startsWith('[[...') && p.endsWith(']]')) return { kind: 3, text: p.slice(5, -2) };
    if (p.startsWith('[...') && p.endsWith(']')) return { kind: 2, text: p.slice(4, -1) };
    if (p.startsWith('[') && p.endsWith(']')) return { kind: 1, text: p.slice(1, -1) };
    return { kind: 0, text: p };
  });
}

/** Mirrors the compiler's matchRoutePattern (static, [param], [...all], [[...opt]]). */
export function matchRoutePattern(path: string, pattern: string): Record<string, string> | null {
  const segs = parsePattern(pattern);
  const t = path.replace(/^\/+|\/+$/g, '');
  const parts = t ? t.split('/') : [];
  const params: Record<string, string> = {};
  for (let i = 0; i < segs.length; i++) {
    const s = segs[i];
    if (s.kind >= 2) {
      if (i !== segs.length - 1) return null;
      const rest = parts.slice(i);
      if (s.kind === 2 && rest.length === 0) return null;
      if (rest.some((r) => r === '')) return null;
      params[s.text] = rest.map(decodeSeg).join('/');
      return params;
    }
    if (i >= parts.length) return null;
    if (s.kind === 1) {
      if (!parts[i]) return null;
      params[s.text] = decodeSeg(parts[i]);
    } else if (decodeSeg(parts[i]) !== s.text) {
      return null;
    }
  }
  return parts.length === segs.length ? params : null;
}

function decodeSeg(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** Negative when pattern a is more specific than b (static > dynamic > catch-all > optional). */
export function compareRouteSpecificity(a: string, b: string): number {
  const sa = parsePattern(a);
  const sb = parsePattern(b);
  for (let i = 0; i < sa.length && i < sb.length; i++) {
    if (sa[i].kind !== sb[i].kind) return sa[i].kind - sb[i].kind;
    if (sa[i].kind === 0 && sa[i].text !== sb[i].text) return sa[i].text < sb[i].text ? -1 : 1;
  }
  if (sa.length !== sb.length) return sb.length - sa.length;
  return a < b ? -1 : a > b ? 1 : 0;
}

function findIntercept(url: string): InterceptHit | null {
  if (typeof __KRATE_NO_INTERCEPT__ !== 'undefined') return null;
  const path = stripBase(new URL(url, location.href).pathname).replace(/^\/+|\/+$/g, '');
  let best: { hit: InterceptHit; pattern: string } | null = null;
  for (const entry of currentChain) {
    for (const slot of entry.s || []) {
      for (const pattern of slot.i || []) {
        if (!matchRoutePattern(path, pattern)) continue;
        if (!best || compareRouteSpecificity(pattern, best.pattern) < 0) {
          best = { hit: { entry, slot, path }, pattern };
        }
      }
    }
  }
  if (best && !findBoundary(appRoot(document), best.hit.slot.key, 'ks:')) return null;
  return best ? best.hit : null;
}

function setSlotInfo(key: string, next: SlotInfo): void {
  currentChain = currentChain.map((e) =>
    e.s && e.s.some((x) => x.key === key) ? { ...e, s: e.s.map((x) => (x.key === key ? next : x)) } : e
  );
}

function syncParams(doc: Document): void {
  // The route pattern of a dynamic page, for useParams(). A static page has
  // none; the empty string says so (the first page's block is not in the DOM
  // any more once the router swapped it out).
  let route = '';
  const routeEl = doc.getElementById('__krate_page');
  if (routeEl) {
    try {
      const data = JSON.parse(routeEl.textContent || '{}') as { r?: unknown };
      if (typeof data.r === 'string') route = data.r;
    } catch {
      /* ignore */
    }
  }
  (globalThis as any).__KRATE_ROUTE__ = route;
  for (const script of Array.from(doc.querySelectorAll('script:not([src])'))) {
    const m = /window\.__KRATE_PARAMS__\s*=\s*(\{[\s\S]*?\})\s*;?\s*$/.exec(script.textContent || '');
    if (!m) continue;
    try {
      (globalThis as any).__KRATE_PARAMS__ = JSON.parse(m[1]);
    } catch {
      /* ignore */
    }
    return;
  }
  delete (globalThis as any).__KRATE_PARAMS__;
}

/**
 * Moves the server-rendered error (a JSON data block the Go server injects into
 * a 500 page, read by error components while they hydrate) from the incoming
 * document to the live one, so an error page shown by soft navigation sees the
 * error of its own response. The block is removed when the new page has none.
 */
function syncErrorData(doc: Document): void {
  const next = doc.getElementById('__krate_error');
  const live = document.getElementById('__krate_error');
  if (!next) {
    if (live) live.remove();
    return;
  }
  const copy = document.importNode(next, true);
  if (live) live.replaceWith(copy);
  else document.head.appendChild(copy);
}

function disposeScopes(ids: string[]): void {
  const fn = (globalThis as any).krateDisposeScopes;
  if (typeof fn === 'function') fn(ids);
}

/**
 * Soft navigation to a URL a mounted slot intercepts: the slot shows the
 * intercepting fragment while the URL becomes the target and the rest of
 * the page (including the children route) stays as it is. The slot's
 * previous content is kept detached (alive) and restored by going back.
 */
async function runIntercept(req: NavRequest, hit: InterceptHit): Promise<void> {
  const from = location.href;
  if (req.kind !== 'pop') {
    if (!dispatch('krate:navigate-start', { url: req.url, from, kind: req.kind, intercept: hit.slot.n }, true)) return;
  }
  const seq = ++navSeq;
  if (pendingAbort) pendingAbort.abort();
  const ctrl = new AbortController();
  pendingAbort = ctrl;
  setStatus('loading');
  const fragURL = location.origin + basePath() + '/' + INTERCEPT_PREFIX + '/' + hit.slot.key + (hit.path ? '/' + hit.path : '');
  let html = '';
  let ok = false;
  try {
    const res = await fetch(fragURL, {
      headers: { Accept: 'text/html' },
      credentials: 'same-origin',
      signal: ctrl.signal,
      cache: req.bypassCache ? 'no-cache' : 'default',
      priority: 'high',
    } as RequestInit);
    html = await res.text();
    ok = res.ok && (isHTMLType(res.headers.get('content-type') || '') || looksLikeHTML(html));
    if (!ok) dispatch('krate:navigate-error', { url: req.url, status: res.status, intercept: hit.slot.n });
  } catch (err) {
    if ((err as any)?.name === 'AbortError' || ctrl.signal.aborted) return;
    dispatch('krate:navigate-error', { url: req.url, status: 0, error: err, intercept: hit.slot.n });
  } finally {
    if (pendingAbort === ctrl) pendingAbort = undefined;
  }
  if (seq !== navSeq) return;
  const doc = ok ? new DOMParser().parseFromString(html, 'text/html') : null;
  const next = doc ? findBoundary(appRoot(doc), hit.slot.key, 'ks:') : null;
  const live = findBoundary(appRoot(document), hit.slot.key, 'ks:');
  let frag: { key?: string; scope?: string } | null = null;
  try {
    const el = doc && doc.getElementById('__krate_route');
    frag = el ? JSON.parse(el.textContent || '{}').frag || null : null;
  } catch {
    frag = null;
  }
  if (!doc || !next || !live || !frag || frag.key !== hit.slot.key || !frag.scope) {
    // The fragment is missing or malformed: show the real page instead,
    // loudly (the error event above, and a console warning).
    try {
      console.warn(`[krate router] intercepting route for ${req.url} (slot @${hit.slot.n}) could not be loaded; navigating to the page`);
    } catch {
      /* ignore */
    }
    setStatus('idle');
    return runNavigation({ ...req });
  }
  if (req.kind === 'push') saveScroll(currentKey);

  // Swap the slot content.
  if (hit.slot.src !== 'intercept') {
    interceptSnapshots.set(currentKey, { key: hit.slot.key, nodes: between(live[0], live[1]), slot: hit.slot, path: docPath });
    for (const n of between(live[0], live[1])) n.parentNode!.removeChild(n);
  } else {
    disposeScopes([hit.slot.scope]);
    clearBetween(live[0], live[1]);
  }
  for (const n of between(next[0], next[1])) live[1].parentNode!.insertBefore(document.importNode(n, true), live[1]);
  // A fragment only adds its stylesheets; the page keeps its own.
  const existing = new Set<string>();
  document.querySelectorAll('link[rel="stylesheet"]').forEach((l) => existing.add((l as HTMLLinkElement).href));
  doc.querySelectorAll('link[rel="stylesheet"][href]').forEach((l) => {
    const abs = new URL(l.getAttribute('href')!, fragURL).href;
    if (existing.has(abs)) return;
    const link = document.createElement('link');
    link.rel = 'stylesheet';
    link.href = abs;
    document.head.appendChild(link);
  });
  setSlotInfo(hit.slot.key, { ...hit.slot, scope: frag.scope, src: 'intercept' });
  runBootScripts(doc);

  const state = { __krate: '', state: req.state === undefined ? null : req.state, __kint: { key: hit.slot.key, base: docPath } };
  if (req.kind === 'push') {
    currentKey = newKey();
    state.__krate = currentKey;
    history.pushState(state, '', req.url);
  } else if (req.kind === 'replace') {
    currentKey = newKey();
    state.__krate = currentKey;
    history.replaceState(state, '', req.url);
  } else if (req.kind === 'pop' && req.restoreKey) {
    currentKey = req.restoreKey;
  }
  renderedPath = pathOf(location.href);
  syncParams(doc);
  updateActiveLinks();
  dispatch('krate:navigate', { url: location.href, status: 200, intercept: hit.slot.n });
  notifyNavigation(location.href);
  setStatus('idle');

  const srcs = scriptsToLoad(doc, fragURL);
  const results = await Promise.all(srcs.map(loadScript));
  if (seq !== navSeq) return;
  if (results.some((r) => !r)) {
    dispatch('krate:navigate-error', { url: location.href, status: 200, error: 'script-load', intercept: hit.slot.n });
    hardNavigate(location.href, true);
    return;
  }
  refreshPageBindings();
  dispatch('krate:navigate-end', { url: location.href, status: 200, intercept: hit.slot.n });
}

/** Back to the page an intercept was opened from: put the slot content back. */
function restoreSnapshot(snap: SlotSnapshot, key: string): boolean {
  const live = findBoundary(appRoot(document), snap.key, 'ks:');
  const current = currentChain.flatMap((e) => e.s || []).find((x) => x.key === snap.key);
  if (!live || !current || current.src !== 'intercept') return false;
  disposeScopes([current.scope]);
  clearBetween(live[0], live[1]);
  for (const n of snap.nodes) live[1].parentNode!.insertBefore(n, live[1]);
  setSlotInfo(snap.key, snap.slot);
  interceptSnapshots.delete(key);
  currentKey = key;
  renderedPath = pathOf(location.href);
  const saved = scrollPositions.get(key);
  if (saved !== undefined) scrollPage(saved, 'restore');
  updateActiveLinks();
  dispatch('krate:navigate', { url: location.href, status: 200 });
  notifyNavigation(location.href);
  emit();
  return true;
}

function sameDocument(url: string): boolean {
  return pathOf(url) === renderedPath;
}

// A newer in-document step (a hash link, or back/forward over a hash entry)
// supersedes a page navigation still loading: it must not swap the page in
// afterwards.
function cancelPending(): void {
  if (status !== 'loading') return;
  navSeq++;
  if (pendingAbort) pendingAbort.abort();
  pendingAbort = undefined;
  endTransition();
  setStatus('idle');
}

/** In-document navigation: only the hash (or nothing) changes. */
function hashNavigate(url: string, req: NavRequest): void {
  cancelPending();
  saveScroll(currentKey);
  if (url !== location.href || req.state !== undefined) {
    if (req.kind === 'replace') {
      history.replaceState(historyEntry(currentKey || newKey(), req.state), '', url);
    } else {
      const prev = historyDocs.get(currentKey);
      currentKey = newKey();
      history.pushState(historyEntry(currentKey, req.state), '', url);
      if (prev) historyPut(currentKey, { ...prev, url });
    }
  }
  const hash = new URL(url).hash;
  if (!scrollToHash(hash) && req.scroll && !hash) scrollPage(0, 'top');
  emit();
}

function start(req: NavRequest): Promise<void> {
  let u: URL;
  try {
    u = new URL(req.url, location.href);
  } catch {
    hardNavigate(req.url);
    return Promise.resolve();
  }
  if (u.origin !== location.origin) {
    hardNavigate(u.href, req.kind === 'replace');
    return Promise.resolve();
  }
  req.url = u.href;
  if ((req.kind === 'push' || req.kind === 'replace') && sameDocument(u.href) && (u.hash || u.href === location.href)) {
    hashNavigate(u.href, req);
    return Promise.resolve();
  }
  if (typeof __KRATE_NO_INTERCEPT__ === 'undefined' && (req.kind === 'push' || req.kind === 'replace')) {
    const hit = findIntercept(u.href);
    if (hit) return runIntercept(req, hit);
  }
  return runNavigation(req);
}

// Event handlers

function clickHandler(e: MouseEvent): void {
  if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
  const t = e.target as Element | null;
  if (!t || typeof t.closest !== 'function') return;
  const a = t.closest('a[data-krate-link]') as HTMLAnchorElement | null;
  if (!a || !isLocalLink(a)) return;
  const href = a.getAttribute('href');
  if (!href) return;
  e.preventDefault();
  void start({
    url: new URL(href, location.href).href,
    kind: a.hasAttribute('data-krate-replace') ? 'replace' : 'push',
    scroll: a.getAttribute('data-krate-scroll') !== 'false',
  });
}

/**
 * True when the form (or its submit button) runs a client action: an island's
 * `<form action={fn}>` (react-compat sets `__krateForm` / `__krateFormAction`)
 * or a server-action form (`data-krate-action`). Those listeners bail once the
 * event is defaultPrevented, so the router must not claim the submit first.
 */
function carriesClientAction(form: HTMLFormElement, submitter: HTMLElement | null): boolean {
  const own = (el: Element | null): boolean => {
    if (!el) return false;
    const a = el as Element & { __krateForm?: unknown; __krateFormAction?: unknown };
    return !!(a.__krateForm || a.__krateFormAction) || el.hasAttribute('data-krate-action');
  };
  return own(form) || own(submitter);
}

function submitHandler(e: SubmitEvent): void {
  if (e.defaultPrevented) return;
  const form = e.target as HTMLFormElement | null;
  if (!form || form.tagName !== 'FORM') return;
  if (form.hasAttribute('data-krate-reload')) return;
  const submitter = (e.submitter || null) as HTMLButtonElement | HTMLInputElement | null;
  if (carriesClientAction(form, submitter)) return;
  const method = ((submitter && submitter.getAttribute('formmethod')) || form.getAttribute('method') || 'get').toLowerCase();
  if (method !== 'get') return;
  const target = (submitter && submitter.getAttribute('formtarget')) || form.getAttribute('target');
  if (target && target !== '_self') return;
  const actionAttr = (submitter && submitter.getAttribute('formaction')) || form.getAttribute('action') || '';
  let action: URL;
  try {
    action = new URL(actionAttr || location.href, location.href);
  } catch {
    return;
  }
  if (action.origin !== location.origin || action.protocol.indexOf('http') !== 0) return;
  let data: FormData;
  try {
    data = submitter ? new FormData(form, submitter) : new FormData(form);
  } catch {
    data = new FormData(form);
    if (submitter && submitter.name) data.append(submitter.name, submitter.value);
  }
  const params = new URLSearchParams();
  for (const [k, v] of data.entries()) {
    // A file input cannot be encoded into a GET query; leave it to the browser.
    if (typeof v !== 'string') return;
    params.append(k, v);
  }
  e.preventDefault();
  action.search = params.toString();
  action.hash = '';
  void start({ url: action.href, kind: 'push', scroll: true });
}

function popstateHandler(e: PopStateEvent): void {
  // The URL already changed; remember where the user was on the entry left.
  saveScroll(currentKey);
  const key = entryKey(e.state);
  const url = location.href;
  if (pathOf(url) === renderedPath) {
    // Hash-only history step within the rendered document.
    cancelPending();
    currentKey = key || currentKey;
    const saved = key ? scrollPositions.get(key) : undefined;
    if (saved !== undefined) scrollPage(saved, 'restore');
    else scrollToHash(location.hash);
    emit();
    return;
  }
  if (typeof __KRATE_NO_INTERCEPT__ === 'undefined') {
    // Back to the page an intercept was opened from.
    const snap = key ? interceptSnapshots.get(key) : undefined;
    if (snap && key && snap.path === pathOf(url) && snap.path === docPath && restoreSnapshot(snap, key)) return;
    // Back/forward to an intercepted entry while its base page is still shown.
    const kint = e.state && typeof e.state === 'object' ? (e.state as any).__kint : null;
    if (kint && kint.base === docPath) {
      const hit = findIntercept(url);
      if (hit && hit.slot.key === kint.key) {
        void runIntercept({ url, kind: 'pop', scroll: false, restoreKey: key }, hit);
        return;
      }
    }
  }
  void runNavigation({ url, kind: 'pop', scroll: true, restoreKey: key });
}

function revalidateHandler(): void {
  invalidatePrefetchCache();
  void refresh();
}

function pagehideHandler(): void {
  saveScroll(currentKey);
  // Hand scroll restoration back to the browser for reloads and cross-document
  // history steps.
  try {
    history.scrollRestoration = 'auto';
  } catch {
    /* ignore */
  }
}

function pageshowHandler(): void {
  unloading = false;
  try {
    history.scrollRestoration = 'manual';
  } catch {
    /* ignore */
  }
}

/** Per-page bindings refreshed after every swap (and by reinitRouter). */
function refreshPageBindings(): void {
  observePrefetchLinks();
  updateActiveLinks();
  applyViewTransitionNames(document);
  // Mark the page scripts as disposable so they're removed and re-executed
  // against the fresh DOM on the next navigation.
  document.querySelectorAll('script[src]').forEach((s) => {
    if (!PERSISTENT_SCRIPT_RE.test((s as HTMLScriptElement).src)) s.setAttribute('data-krate-spa', '');
  });
}

// Public API

function refresh(): Promise<void> {
  const live = liveRouter();
  if (live) return live.refresh();
  if (!initialized || typeof location === 'undefined') {
    if (typeof location !== 'undefined') location.reload();
    return Promise.resolve();
  }
  if (typeof __KRATE_NO_INTERCEPT__ === 'undefined' && renderedPath !== docPath) {
    // The URL shows an intercepted route: refresh the slot content.
    const hit = findIntercept(location.href);
    if (hit && hit.slot.src === 'intercept') {
      return runIntercept({ url: location.href, kind: 'refresh', scroll: false, bypassCache: true }, hit);
    }
  }
  return runNavigation({ url: location.href, kind: 'refresh', scroll: false, bypassCache: true });
}

function push(url: string, opts: NavigateOptions = {}): Promise<void> {
  if (!initialized) {
    const live = liveRouter();
    if (live) return live.push(url, opts);
    const nav = pageNavigate();
    if (nav) nav(url, { ...opts, replace: false });
    else if (typeof location !== 'undefined') location.assign(withBase(url));
    return Promise.resolve();
  }
  return start({ url: withBase(url), kind: 'push', scroll: opts.scroll !== false, state: opts.state });
}

function replace(url: string, opts: NavigateOptions = {}): Promise<void> {
  if (!initialized) {
    const live = liveRouter();
    if (live) return live.replace(url, opts);
    const nav = pageNavigate();
    if (nav) nav(url, { ...opts, replace: true });
    else if (typeof location !== 'undefined') location.replace(withBase(url));
    return Promise.resolve();
  }
  return start({ url: withBase(url), kind: 'replace', scroll: opts.scroll !== false, state: opts.state });
}

/**
 * The router API. Every navigation method resolves once the new route's DOM
 * and URL are in place (page scripts may still be loading).
 *
 * - push(url, opts) / replace(url, opts): client navigation.
 * - back() / forward(): history traversal.
 * - refresh(): re-fetches the current route (bypassing the prefetch cache)
 *   and swaps it in place, keeping scroll position and history.
 * - prefetch(url): warms the document (and its page chunk) for a later visit.
 */
export const krateRouter = {
  push,
  replace,
  back(): void {
    if (typeof history !== 'undefined') history.back();
  },
  forward(): void {
    if (typeof history !== 'undefined') history.forward();
  },
  refresh,
  prefetch(url: string): Promise<void> {
    const live = liveRouter();
    if (live) return live.prefetch(url);
    if (!initialized || typeof location === 'undefined') return Promise.resolve();
    let u: URL;
    try {
      u = new URL(withBase(url), location.href);
    } catch {
      return Promise.resolve();
    }
    if (u.origin !== location.origin) return Promise.resolve();
    return prefetchPage(u.href);
  },
  subscribe: subscribeNavigation,
  getState: getNavigationState,
  invalidate: invalidatePrefetchCache,
};

/**
 * Programmatic SPA navigation. Falls back to a full page load when the router
 * has not initialized (e.g. before hydration). Returns false when handled
 * client-side, true when a full navigation was triggered.
 */
export function navigate(url: string, opts: NavigateOptions = {}): boolean {
  if (initialized || liveRouter()) {
    void (opts.replace ? replace(url, opts) : push(url, opts));
    return false;
  }
  if (typeof location !== 'undefined') {
    if (opts.replace) location.replace(withBase(url));
    else location.assign(withBase(url));
  }
  return true;
}

export function initRouter(): void {
  if (typeof document === 'undefined') return;
  if (initialized) {
    refreshPageBindings();
    return;
  }
  initialized = true;
  (globalThis as any)[LIVE_ROUTER] = krateRouter;

  // The first document ran its own boot scripts.
  document.querySelectorAll('script[data-krate-boot]').forEach((s) => bootRan.add(s.textContent || ''));
  renderedPath = pathOf(location.href);
  currentChain = readRouteChain(document);
  docAttrSnap = docAttrsOf(document);
  docPath = renderedPath;
  currentKey = entryKey(history.state) || newKey();
  initialKey = currentKey;
  if (entryKey(history.state) === undefined) {
    try {
      history.replaceState(historyEntry(currentKey, history.state), '', location.href);
    } catch {
      /* ignore */
    }
  }
  try {
    history.scrollRestoration = 'manual';
  } catch {
    /* ignore */
  }

  document.addEventListener('click', clickHandler);
  if (typeof __KRATE_NO_GET_FORMS__ === 'undefined') document.addEventListener('submit', submitHandler as EventListener);
  window.addEventListener('popstate', popstateHandler);
  window.addEventListener('krate:revalidate', revalidateHandler);
  window.addEventListener('pagehide', pagehideHandler);
  window.addEventListener('pageshow', pageshowHandler);
  setupPrefetch();
  refreshPageBindings();
}

/**
 * Called at the end of every page hydration script. The router keeps its
 * listeners and caches; only the per-page bindings are refreshed.
 */
export function reinitRouter(): void {
  initRouter();
}

/** Tears the router down (tests and embedders that unmount Krate). */
export function destroyRouter(): void {
  if (!initialized) return;
  initialized = false;
  loadedBuild = undefined;
  if ((globalThis as any)[LIVE_ROUTER] === krateRouter) delete (globalThis as any)[LIVE_ROUTER];
  document.removeEventListener('click', clickHandler);
  if (typeof __KRATE_NO_GET_FORMS__ === 'undefined') document.removeEventListener('submit', submitHandler as EventListener);
  window.removeEventListener('popstate', popstateHandler);
  window.removeEventListener('krate:revalidate', revalidateHandler);
  window.removeEventListener('pagehide', pagehideHandler);
  window.removeEventListener('pageshow', pageshowHandler);
  document.removeEventListener('mouseover', prefetchHoverHandler);
  document.removeEventListener('focusin', prefetchHoverHandler);
  document.removeEventListener('mouseout', prefetchCancelHandler);
  document.removeEventListener('focusout', prefetchCancelHandler);
  for (const name of PRESS_EVENTS) document.removeEventListener(name, prefetchPressHandler);
  for (const timer of prefetchTimers.values()) clearTimeout(timer);
  prefetchTimers = new Map();
  if (prefetchObserver) {
    prefetchObserver.disconnect();
    prefetchObserver = null;
  }
  if (pendingAbort) pendingAbort.abort();
  pendingAbort = undefined;
  navSeq++;
  prefetchCache.clear();
  prefetchInflight.clear();
  loadedAssets.clear();
  canonicalUrls.clear();
  historyDocs.clear();
  initialKey = '';
  cacheGen++;
  scrollPositions.clear();
  errorPageCache.clear();
  bootRan.clear();
  listeners.clear();
  status = 'idle';
  unloading = false;
  document.documentElement.removeAttribute(NAVIGATING_ATTR);
  endTransition();
  currentChain = [];
  interceptSnapshots.clear();
  docPath = '';
}
