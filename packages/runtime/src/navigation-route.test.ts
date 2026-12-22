import { afterEach, describe, expect, it } from 'vitest';
import { createEffect } from './signal.js';
import { krateResetNavigation, krateRouteStore, useParams, usePathname } from './navigation.js';
import * as server from './navigation-server.js';

const g = globalThis as { __KRATE_ROUTE__?: string };
const STORE = Symbol.for('krate.request.store');
const stores = globalThis as Record<symbol, unknown>;
// Compiled code reads a hook result through its getter.
const read = (v: unknown) => (v as () => unknown)();

describe('the route pattern of a dynamic page', () => {
  afterEach(() => {
    delete g.__KRATE_ROUTE__;
    krateResetNavigation();
  });

  it('gives useParams() the params of the URL', () => {
    history.pushState({}, '', '/docs/a%20b/%C3%BC/');
    g.__KRATE_ROUTE__ = '/docs/[...slug]';
    expect(read(useParams())).toEqual({ slug: ['a b', 'ü'] });
    history.pushState({}, '', '/x/%22%3C%2Fscript%3E%E2%80%A8/');
    g.__KRATE_ROUTE__ = '/x/[id]';
    expect(read(useParams())).toEqual({ id: '"</script>\u2028' });
  });

  it('is the new page the first time a page mounted by the router reads it', () => {
    history.pushState({}, '', '/blog/a/');
    g.__KRATE_ROUTE__ = '/blog/[slug]';
    expect(read(useParams())).toEqual({ slug: 'a' });
    // The router replaced the page; it has not announced that yet.
    history.pushState({}, '', '/shop/7/');
    g.__KRATE_ROUTE__ = '/shop/[id]';
    expect(read(useParams())).toEqual({ id: '7' });
    expect(read(usePathname())).toBe('/shop/7');
    delete g.__KRATE_ROUTE__;
    history.pushState({}, '', '/about/');
    expect(read(useParams())).toEqual({});
  });

  it('keeps its params while the router replaces the page', () => {
    history.pushState({}, '', '/blog/a/');
    g.__KRATE_ROUTE__ = '/blog/[slug]';
    const params = useParams();
    const path = usePathname();
    const store = krateRouteStore();
    expect(store.getSnapshot().pathname).toBe('/blog/a');
    const announce = () => window.dispatchEvent(new Event('krate:navigate-end'));
    // Back to another route: the URL is ahead of the page.
    history.pushState({}, '', '/docs/intro/');
    announce();
    expect(read(params)).toEqual({ slug: 'a' });
    expect(read(path)).toBe('/blog/a');
    expect(store.getSnapshot().pathname).toBe('/blog/a');
    // A URL of the same route is the page's own.
    history.pushState({}, '', '/blog/b/?q=1');
    announce();
    expect(read(params)).toEqual({ slug: 'b' });
    expect(store.getSnapshot().search).toBe('?q=1');
  });

  it('follows the URL of a rewritten page, which never matches', () => {
    history.pushState({}, '', '/a/');
    g.__KRATE_ROUTE__ = '/blog/[slug]';
    const path = usePathname();
    history.pushState({}, '', '/b/');
    window.dispatchEvent(new Event('krate:navigate-end'));
    expect(read(path)).toBe('/b');
  });

  it('does not run readers again while the URL is the same', () => {
    history.pushState({}, '', '/blog/a/');
    g.__KRATE_ROUTE__ = '/blog/[slug]';
    let runs = 0;
    const params = useParams();
    createEffect(() => {
      read(params);
      runs++;
    });
    const before = runs;
    useParams();
    usePathname();
    window.dispatchEvent(new Event('krate:navigate-end'));
    expect(runs).toBe(before);
  });
});

describe('the router hooks of a request', () => {
  afterEach(() => {
    delete stores[STORE];
  });
  const at = (ctx: Record<string, unknown>) => {
    stores[STORE] = { getStore: () => ({ method: 'GET', headers: new Headers(), cookies: new Map(), searchParams: {}, ...ctx }) };
  };

  it('match its own URL against the route pattern', () => {
    at({ url: '/r/caf%C3%A9/?q=1', route: '/r/[id]/', params: { id: 'café' } });
    expect(server.useParams()).toEqual({ id: 'café' });
    expect(server.usePathname()).toBe('/r/caf%C3%A9');
    // Its params are decoded already.
    at({ url: '/r/%2541/', route: '/r/[id]', params: { id: '%41' } });
    expect(server.useParams()).toEqual({ id: '%41' });
    at({ url: '/d/a/b/', route: '/d/[...slug]', params: { slug: 'a/b' } });
    expect(server.useParams()).toEqual({ slug: ['a', 'b'] });
    at({ url: '/about/', route: '/about/', params: {} });
    expect(server.useParams()).toEqual({});
  });

  it('read a pattern given as the URL', () => {
    at({ url: '/r/[id]', params: { id: 'a%20b' } });
    expect(server.useParams()).toEqual({ id: 'a b' });
    expect(server.usePathname()).toBe('/r/a%20b');
  });
});
