import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';

// The facade stands in for the router in a runtime that loads the router as a
// separate chunk. These tests play the part of that chunk: they register a
// fake started router the way router.ts does and announce it.

const LIVE = Symbol.for('krate.router');

type Facade = typeof import('./router-facade');

function fakeRouter() {
  return {
    push: vi.fn(async () => {}),
    replace: vi.fn(async () => {}),
    refresh: vi.fn(async () => {}),
    prefetch: vi.fn(async () => {}),
    subscribe: vi.fn(() => vi.fn()),
    getState: vi.fn(() => ({ url: 'http://x/live', pathname: '/live', search: '', hash: '', status: 'idle' as const })),
    invalidate: vi.fn(),
  };
}

function start(router: ReturnType<typeof fakeRouter>): void {
  (globalThis as any)[LIVE] = router;
  window.dispatchEvent(new Event('krate:router-ready'));
}

let facade: Facade;

// Each test loads a fresh copy of the module, which listens on window.
let listeners: Array<[string, EventListenerOrEventListenerObject]> = [];

beforeEach(async () => {
  // The facade schedules its chunk load with timers; none may outlive a test.
  vi.useFakeTimers();
  vi.resetModules();
  listeners = [];
  const add = window.addEventListener.bind(window);
  vi.spyOn(window, 'addEventListener').mockImplementation(((type: string, fn: EventListenerOrEventListenerObject, opts?: unknown) => {
    listeners.push([type, fn]);
    add(type, fn, opts as AddEventListenerOptions);
  }) as typeof window.addEventListener);
  delete (globalThis as any)[LIVE];
  document.head.innerHTML = '<script src="http://localhost/chunks/runtime.abc123.js"></script>';
  document.body.innerHTML = '';
  vi.stubGlobal('__KRATE_ROUTER_CHUNK__', 'router.def456.js');
  appended = [];
  const append = document.head.appendChild.bind(document.head);
  vi.spyOn(document.head, 'appendChild').mockImplementation(((node: Node) => {
    if (node instanceof HTMLScriptElement) appended.push(node);
    return node;
  }) as typeof document.head.appendChild);
  void append;
  facade = await import('./router-facade');
});

afterEach(() => {
  vi.clearAllTimers();
  vi.useRealTimers();
  for (const [type, fn] of listeners) window.removeEventListener(type, fn);
  vi.restoreAllMocks();
  delete (globalThis as any)[LIVE];
  delete (globalThis as any).initRouter;
  vi.unstubAllGlobals();
});

// jsdom does not load scripts and fails them at once, which removes them
// again, so the tests watch what is appended.
let appended: HTMLScriptElement[] = [];
const routerScripts = () => appended.filter((s) => s.src.includes('/router.'));

describe('router facade before the router chunk', () => {
  it('reads the state from the location', () => {
    history.replaceState(null, '', '/docs/a?x=1#h');
    expect(facade.getNavigationState()).toMatchObject({ pathname: '/docs/a', search: '?x=1', hash: '#h', status: 'idle' });
  });

  it('does not load the router chunk until asked, then loads it next to the runtime chunk', () => {
    expect(routerScripts()).toHaveLength(0);
    document.dispatchEvent(new Event('pointerdown'));
    // No chunk is asked for before initRouter schedules it.
    expect(routerScripts()).toHaveLength(0);
    facade.initRouter();
    document.dispatchEvent(new Event('pointerdown'));
    const scripts = routerScripts();
    expect(scripts).toHaveLength(1);
    expect(scripts[0].src).toBe('http://localhost/chunks/router.def456.js');
    expect(scripts[0].async).toBe(true);
    document.dispatchEvent(new Event('keydown'));
    expect(routerScripts()).toHaveLength(1);
  });

  it('loads the chunk when something needs the router', () => {
    void facade.krateRouter.prefetch('/next');
    expect(routerScripts()).toHaveLength(1);
  });

  it('holds a prefetch until the router starts, then hands it over', async () => {
    const router = fakeRouter();
    const done = facade.krateRouter.prefetch('/next');
    expect(router.prefetch).not.toHaveBeenCalled();
    start(router);
    await done;
    expect(router.prefetch).toHaveBeenCalledWith('/next');
  });

  it('does not load the router chunk for a subscriber', () => {
    facade.subscribeNavigation(vi.fn());
    expect(routerScripts()).toHaveLength(0);
  });

  it('attaches a subscription to the router once it starts, and tells the subscriber the current state', () => {
    const router = fakeRouter();
    const fn = vi.fn();
    const off = facade.subscribeNavigation(fn);
    expect(router.subscribe).not.toHaveBeenCalled();
    start(router);
    expect(router.subscribe).toHaveBeenCalledWith(fn);
    expect(fn).toHaveBeenCalledWith(expect.objectContaining({ pathname: '/live' }));
    off();
  });

  it('answers a hash change to a subscriber that is waiting for the router', () => {
    const fn = vi.fn();
    const off = facade.subscribeNavigation(fn);
    history.replaceState(null, '', '/#section');
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    expect(fn).toHaveBeenCalledWith(expect.objectContaining({ hash: '#section' }));
    off();
    fn.mockClear();
    window.dispatchEvent(new HashChangeEvent('hashchange'));
    expect(fn).not.toHaveBeenCalled();
  });

  it('does not attach a subscription that was cancelled while waiting', () => {
    const router = fakeRouter();
    const off = facade.subscribeNavigation(vi.fn());
    off();
    start(router);
    expect(router.subscribe).not.toHaveBeenCalled();
  });

  it('refreshes the route when revalidated data arrives before the router starts', () => {
    const router = fakeRouter();
    window.dispatchEvent(new Event('krate:revalidate'));
    expect(routerScripts()).toHaveLength(1);
    start(router);
    expect(router.refresh).toHaveBeenCalledTimes(1);
  });
});

describe('router facade after the router chunk', () => {
  it('sends the whole API to the started router', async () => {
    const router = fakeRouter();
    start(router);
    await facade.krateRouter.push('/a', { scroll: false });
    await facade.krateRouter.replace('/b');
    await facade.krateRouter.refresh();
    await facade.krateRouter.prefetch('/c');
    facade.krateRouter.invalidate('/c');
    expect(router.push).toHaveBeenCalledWith('/a', { scroll: false });
    expect(router.replace).toHaveBeenCalledWith('/b', {});
    expect(router.refresh).toHaveBeenCalled();
    expect(router.prefetch).toHaveBeenCalledWith('/c');
    expect(router.invalidate).toHaveBeenCalledWith('/c');
    expect(facade.getNavigationState().pathname).toBe('/live');
  });

  it('navigate() goes through the router and reports that it handled the navigation', () => {
    const router = fakeRouter();
    start(router);
    expect(facade.navigate('/a')).toBe(false);
    expect(router.push).toHaveBeenCalledWith('/a', {});
    expect(facade.navigate('/b', { replace: true })).toBe(false);
    expect(router.replace).toHaveBeenCalledWith('/b', { replace: true });
  });

  it('subscribes directly', () => {
    const router = fakeRouter();
    start(router);
    const fn = vi.fn();
    facade.subscribeNavigation(fn);
    expect(router.subscribe).toHaveBeenCalledWith(fn);
  });

  it('lets the router chunk own initRouter once it replaced the global', () => {
    const real = vi.fn();
    (globalThis as any).initRouter = real;
    facade.initRouter();
    expect(real).toHaveBeenCalledTimes(1);
  });

  it('does not refresh on revalidate itself: the started router listens', () => {
    const router = fakeRouter();
    start(router);
    window.dispatchEvent(new Event('krate:revalidate'));
    expect(router.refresh).not.toHaveBeenCalled();
  });
});
