// Router hooks for client code: usePathname, useSearchParams, useParams,
// useRouter and useSelectedLayoutSegment(s), with the Next.js signatures.
//
// Each hook returns a derived getter (see krateDerived). Code compiled from
// React source reads a hook result through krateHook(), so the value follows
// the URL across SPA navigation, back and forward. The getters carry the
// current value as their string/JSON form too, for code that does not go
// through the compiler's hook lowering.

import { createSignal, krateDerived } from './signal.js';
import { getRequestContext } from './request-context.js';
import * as serverNav from './navigation-server.js';
import { getNavigationState, krateRouter, subscribeNavigation } from './router.js';

interface RouteSnapshot {
  pathname: string;
  search: string;
  /** The route pattern of the current document ("/blog/[slug]"), "" for a static route. */
  route: string;
}

/** The route pattern the compiler wrote into a dynamic page ("/blog/[slug]"). */
function documentRoute(): string {
  const set = (globalThis as { __KRATE_ROUTE__?: unknown }).__KRATE_ROUTE__;
  if (typeof set === 'string') return set;
  if (typeof document === 'undefined') return '';
  const el = document.getElementById('__krate_page');
  if (!el) return '';
  try {
    const data = JSON.parse(el.textContent || '{}') as { r?: string };
    return typeof data.r === 'string' ? data.r : '';
  } catch {
    return '';
  }
}

/** The path without a trailing slash, as Next.js reports it ("/" stays). */
function cleanPath(pathname: string): string {
  return pathname.length > 1 && pathname.endsWith('/') ? pathname.replace(/\/+$/, '') || '/' : pathname;
}

/**
 * The page a build-time render outside the browser is for: the compiler sets
 * __KRATE_PRERENDER__ before it server renders an island, so the router hooks
 * see the page's path instead of "/".
 */
function prerenderSnapshot(): RouteSnapshot {
  const nav = (globalThis as { __KRATE_PRERENDER__?: { pathname?: unknown; route?: unknown } }).__KRATE_PRERENDER__;
  if (nav && typeof nav.pathname === 'string') {
    return { pathname: cleanPath(nav.pathname), search: '', route: typeof nav.route === 'string' ? nav.route : '' };
  }
  krateMarkPrerenderUnknown();
  return { pathname: '/', search: '', route: '' };
}

/**
 * Records that a build-time render read a route value it cannot know (the
 * path of a page rendered per request, or the query): the compiler then has
 * the island render over its server markup in the browser instead of
 * hydrating it, so attributes made from that value are patched.
 */
export function krateMarkPrerenderUnknown(): void {
  if (typeof location !== 'undefined') return;
  (globalThis as { __KRATE_PRERENDER_NAV_UNKNOWN__?: boolean }).__KRATE_PRERENDER_NAV_UNKNOWN__ = true;
}

function snapshot(): RouteSnapshot {
  if (typeof location === 'undefined') return prerenderSnapshot();
  const { pathname, search } = getNavigationState();
  return { pathname: cleanPath(pathname), search, route: documentRoute() };
}

/** Whether a pathname is one of a route pattern's ("/blog/[slug]"). */
export function matchesRoute(route: string, pathname: string): boolean {
  const pat = route.split('/').filter(Boolean);
  const parts = pathname.split('/').filter(Boolean);
  for (let i = 0; i < pat.length; i++) {
    if (pat[i].startsWith('[[...')) return true;
    if (i >= parts.length) return false;
    if (pat[i].startsWith('[...')) return true;
    if (!pat[i].startsWith('[') && safeDecode(pat[i]) !== safeDecode(parts[i])) return false;
  }
  return parts.length === pat.length;
}

/**
 * The route after prev: the live one, but prev while a dynamic page is about
 * to be replaced. Back and forward change the URL first, and the page's own
 * pattern would read params out of a path of another route.
 */
function follow(prev: RouteSnapshot): RouteSnapshot {
  const next = snapshot();
  if (next.pathname === prev.pathname && next.search === prev.search && next.route === prev.route) return prev;
  const leaving =
    next.route !== '' &&
    next.route === prev.route &&
    !matchesRoute(next.route, next.pathname) &&
    matchesRoute(prev.route, prev.pathname);
  return leaving ? prev : next;
}

let state: (() => RouteSnapshot) | null = null;
let refreshState: (() => void) | null = null;

/** The shared reactive route snapshot; created on first use, in the browser only. */
function routeState(): () => RouteSnapshot {
  if (state) {
    // A page mounts before the router announces the navigation: its first
    // read is already of the new URL.
    refreshState?.();
    return state;
  }
  let last = snapshot();
  const [read, write] = createSignal<RouteSnapshot>(last);
  state = read;
  if (typeof window !== 'undefined') {
    const refresh = () => {
      const next = follow(last);
      if (next === last) return;
      last = next;
      write(next);
    };
    refreshState = refresh;
    subscribeNavigation(refresh);
    // The router swaps the document before it emits the final status.
    window.addEventListener('krate:navigate-end', refresh);
  }
  return read;
}

/**
 * An external store of the route for React-model components (Preact compat and
 * real React islands), which read hook results as plain values and re-render
 * when the URL changes. The snapshot object only changes with the route.
 */
export function krateRouteStore(): { subscribe: (cb: () => void) => () => void; getSnapshot: () => RouteSnapshot } {
  let last: RouteSnapshot | null = null;
  const getSnapshot = (): RouteSnapshot => {
    last = last ? follow(last) : snapshot();
    return last;
  };
  const subscribe = (cb: () => void): (() => void) => {
    const off = subscribeNavigation(cb);
    // The router swaps the document before it emits the final status.
    if (typeof window !== 'undefined') window.addEventListener('krate:navigate-end', cb);
    return () => {
      off();
      if (typeof window !== 'undefined') window.removeEventListener('krate:navigate-end', cb);
    };
  };
  return { subscribe, getSnapshot };
}

let nowKey = '';
let nowVal: { pathname: string; search: string; params: Record<string, string | string[]> } | null = null;

/**
 * The current route as plain values (search without the "?"), readable anywhere (not a hook): in an
 * effect, an event handler or outside any component. The object keeps its
 * identity while the URL is unchanged. In Krate-compiled code the read is
 * tracked, so a binding that reads it follows navigation.
 */
export function krateCurrentRoute(): { pathname: string; search: string; params: Record<string, string | string[]> } {
  if (getRequestContext()) {
    const params = serverNav.useParams();
    return { pathname: serverNav.usePathname(), search: serverNav.useSearchParams().toString(), params };
  }
  // The build renders the islands of all pages in one process: the page is
  // the one it names now, not the first one a signal would keep.
  const s = typeof location === 'undefined' ? snapshot() : routeState()();
  const key = s.pathname + '\0' + s.search + '\0' + s.route;
  if (!nowVal || key !== nowKey) {
    nowKey = key;
    nowVal = { pathname: s.pathname, search: s.search.replace(/^\?/, ''), params: matchRouteParams(s.route, s.pathname) };
  }
  return nowVal;
}

/** The params a route pattern matches in a pathname (see useParams). */
export function krateMatchParams(route: string, pathname: string): Record<string, string | string[]> {
  return matchRouteParams(route, pathname);
}

/** The path segments below depth (see useSelectedLayoutSegments). */
export function krateLayoutSegments(pathname: string, depth?: number): string[] {
  return pathname.split('/').filter(Boolean).map(safeDecode).slice(typeof depth === 'number' ? depth : 0);
}

/** Test hook: forgets the shared snapshot so the next hook call reads the URL again. */
export function krateResetNavigation(): void {
  state = null;
  refreshState = null;
}

function describe<T>(getter: () => T, text: () => string): () => T {
  // A getter that reads as its value: `${usePathname()}` works for code that
  // was not lowered to read hook results through a getter.
  const g = getter as unknown as { toString: () => string; valueOf: () => unknown; toJSON: () => unknown };
  g.toString = text;
  g.toJSON = () => getter();
  return getter;
}

/** The current URL path without the base path and the query ("/blog/hello"). */
export function usePathname(): string {
  // Server rendering runs the page source as written, so a hook returns the
  // plain value for the request being rendered.
  if (getRequestContext()) return serverNav.usePathname();
  const read = routeState();
  const derived = krateDerived(() => read().pathname);
  return describe(derived, () => derived()) as unknown as string;
}

/** The query string as a URLSearchParams (read-only in Next.js). */
export function useSearchParams(): URLSearchParams {
  if (getRequestContext()) return serverNav.useSearchParams();
  krateMarkPrerenderUnknown();
  const read = routeState();
  const derived = krateDerived(() => new URLSearchParams(read().search));
  return describe(derived, () => read().search) as unknown as URLSearchParams;
}

type ParamValue = string | string[];

function safeDecode(segment: string): string {
  try {
    return decodeURIComponent(segment);
  } catch {
    return segment;
  }
}

/**
 * Matches a pathname against a route pattern ("/blog/[slug]", "/docs/[...rest]",
 * "/shop/[[...path]]"). Catch-all params are arrays; an optional catch-all that
 * matched nothing is absent.
 */
function matchRouteParams(route: string, pathname: string): Record<string, ParamValue> {
  const out: Record<string, ParamValue> = {};
  if (!route) return out;
  const pat = route.split('/').filter(Boolean);
  const parts = pathname.split('/').filter(Boolean);
  for (let i = 0; i < pat.length; i++) {
    const seg = pat[i];
    const m = /^\[(\[)?(\.\.\.)?([^\]]+)\]?\]$/.exec(seg);
    if (!m) continue;
    const name = m[3];
    if (m[2]) {
      const rest = parts.slice(i).map(safeDecode);
      if (rest.length > 0) out[name] = rest;
      return out;
    }
    if (i < parts.length) out[name] = safeDecode(parts[i]);
  }
  return out;
}

/** The dynamic route params of the current page ({ slug: "hello" }). */
export function useParams<T extends Record<string, ParamValue> = Record<string, ParamValue>>(): T {
  if (getRequestContext()) return serverNav.useParams<T>();
  const read = routeState();
  const derived = krateDerived(() => {
    const s = read();
    return matchRouteParams(s.route, s.pathname) as T;
  });
  return describe(derived, () => JSON.stringify(derived())) as unknown as T;
}

export interface AppRouterInstance {
  push(href: string, options?: { scroll?: boolean }): void;
  replace(href: string, options?: { scroll?: boolean }): void;
  back(): void;
  forward(): void;
  refresh(): void;
  prefetch(href: string): void;
}

const routerInstance: AppRouterInstance = {
  push: (href, options) => void krateRouter.push(href, options),
  replace: (href, options) => void krateRouter.replace(href, options),
  back: () => krateRouter.back(),
  forward: () => krateRouter.forward(),
  refresh: () => void krateRouter.refresh(),
  prefetch: (href) => void krateRouter.prefetch(href),
};

/** Programmatic navigation: push, replace, back, forward, refresh, prefetch. */
export function useRouter(): AppRouterInstance {
  if (getRequestContext()) return serverNav.useRouter();
  return routerInstance;
}

/**
 * The path segments below depth, as the layout at that depth sees them:
 * `useSelectedLayoutSegments()` in app/dashboard/layout.tsx on
 * /dashboard/settings/profile is ["settings", "profile"]. The compiler passes
 * the layout's depth; a call without one counts from the root.
 */
export function useSelectedLayoutSegments(parallelRouteKey?: string, depth?: number): string[] {
  if (getRequestContext()) return serverNav.useSelectedLayoutSegments(parallelRouteKey, depth);
  const read = routeState();
  void parallelRouteKey;
  const at = typeof depth === 'number' ? depth : 0;
  const derived = krateDerived(() => {
    const parts = read().pathname.split('/').filter(Boolean).map(safeDecode);
    return parts.slice(at);
  });
  return describe(derived, () => derived().join('/')) as unknown as string[];
}

/** The first segment below the layout, or null on the layout's own page. */
export function useSelectedLayoutSegment(parallelRouteKey?: string, depth?: number): string | null {
  if (getRequestContext()) return serverNav.useSelectedLayoutSegment(parallelRouteKey, depth);
  const read = routeState();
  void parallelRouteKey;
  const at = typeof depth === 'number' ? depth : 0;
  const derived = krateDerived(() => {
    const parts = read().pathname.split('/').filter(Boolean).map(safeDecode);
    return parts.length > at ? parts[at] : null;
  });
  return describe(derived, () => String(derived())) as unknown as string | null;
}

/** Throws the signal the host answers with a redirect while rendering; navigates in the browser. */
export function redirect(url: string): never {
  if (typeof location !== 'undefined') void krateRouter.push(url);
  const err = new Error('Server action redirect to ' + url) as Error & { __krateRedirect: string };
  err.__krateRedirect = url;
  throw err;
}

/** redirect() that a page or API route answers with 308 instead of 307. */
export function permanentRedirect(url: string): never {
  if (typeof location !== 'undefined') void krateRouter.push(url);
  const err = new Error('Server action redirect to ' + url) as Error & { __krateRedirect: string; __krateRedirectStatus: number };
  err.__krateRedirect = url;
  err.__krateRedirectStatus = 308;
  throw err;
}

export { notFound, forbidden, unauthorized } from './request-context.js';
