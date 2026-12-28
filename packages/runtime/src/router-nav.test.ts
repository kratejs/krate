import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest';
import {
  initRouter,
  destroyRouter,
  krateRouter,
} from './router';
import { callServerAction } from './actions';
import { swapPreservingIslands, unmountIslandsIn } from './island-swap';
import { mountIslands as mountFakes, checkIslands, island as srv, wrapper, type FakeIsland as SlotFake } from './island-fakes.test.helpers';

// A fetch mock serving documents by path. Each route is either a page body or
// a full response description.
interface Route {
  status?: number;
  body?: string;
  type?: string;
  /** Final URL after a redirect. */
  redirect?: string;
  /** Rejects with this error (network failure). */
  fail?: Error;
  /** Resolves only when the gate is opened. */
  gate?: Promise<void>;
  /** Extra response headers. */
  headers?: Record<string, string>;
}

function page(title: string, body: string, head = ''): string {
  return `<!doctype html><html><head><title>${title}</title>${head}</head><body><div id="root">${body}</div></body></html>`;
}

let routes: Record<string, Route>;
let fetchMock: ReturnType<typeof vi.fn>;
let hardNavs: Array<[string, boolean]>;

function installFetch(): void {
  fetchMock = vi.fn(async (input: string, init?: RequestInit) => {
    const u = new URL(input, location.href);
    const r = routes[u.pathname + u.search] ?? routes[u.pathname];
    if (!r) {
      return mockResponse({ status: 404, body: 'nope', type: 'text/plain' }, u.href);
    }
    if (r.gate) await r.gate;
    if (init?.signal?.aborted) {
      const e = new Error('aborted');
      e.name = 'AbortError';
      throw e;
    }
    if (r.fail) throw r.fail;
    return mockResponse(r, r.redirect ? new URL(r.redirect, location.href).href : u.href);
  });
  vi.stubGlobal('fetch', fetchMock);
}

function mockResponse(r: Route, url: string): Response {
  const status = r.status ?? 200;
  return {
    ok: status >= 200 && status < 300,
    status,
    url,
    redirected: !!r.redirect,
    headers: new Headers({ 'content-type': r.type ?? 'text/html; charset=utf-8', ...r.headers }),
    text: async () => r.body ?? '',
    json: async () => JSON.parse(r.body ?? 'null'),
  } as unknown as Response;
}

function link(href: string, text: string, attrs = ''): string {
  return `<a data-krate-link href="${href}" ${attrs}>${text}</a>`;
}

function click(el: Element): void {
  el.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, button: 0 }));
}

/** Goes back or forward and waits for the browser to say so, then for the page. */
async function traverse(dir: 'back' | 'forward'): Promise<void> {
  const popped = new Promise((r) => window.addEventListener('popstate', r, { once: true }));
  history[dir]();
  await popped;
  await settle();
}

async function settle(): Promise<void> {
  for (let i = 0; i < 10; i++) await Promise.resolve();
  await new Promise((r) => setTimeout(r, 0));
  for (let i = 0; i < 10; i++) await Promise.resolve();
}

function events(name: string): Array<Record<string, unknown>> {
  const got: Array<Record<string, unknown>> = [];
  window.addEventListener(name, (e) => got.push((e as CustomEvent).detail));
  return got;
}

beforeEach(() => {
  destroyRouter();
  (globalThis as any).__KRATE_CFG__ = { viewTransitions: false };
  history.replaceState(null, '', '/');
  document.title = 'Home';
  document.head.innerHTML = '<title>Home</title>';
  document.body.innerHTML = `<div id="root"><h1>Home</h1>${link('/about', 'About')}${link('/docs', 'Docs')}${link('/docs-old', 'Old')}</div>`;
  routes = {
    '/about': { body: page('About', `<h1>About</h1>${link('/', 'Home')}`) },
    '/docs': { body: page('Docs', `<h1>Docs</h1>${link('/docs', 'Docs')}${link('/docs/intro', 'Intro')}`) },
    '/docs/intro': { body: page('Intro', `<h1>Intro</h1>${link('/docs', 'Docs')}${link('/docs-old', 'Old')}`) },
  };
  installFetch();
  hardNavs = [];
  (globalThis as any).__krateHardNavigate = (url: string, replace: boolean) => hardNavs.push([url, replace]);
  initRouter();
});

afterEach(() => {
  destroyRouter();
  vi.unstubAllGlobals();
  delete (globalThis as any).__krateHardNavigate;
  delete (globalThis as any).__KRATE_CFG__;
  delete (document as any).startViewTransition;
});

describe('SPA navigation', () => {
  it('loads a document of another build with a full navigation', async () => {
    document.head.insertAdjacentHTML('beforeend', '<meta name="krate-build" content="build-a">');
    routes['/next'] = { body: page('Next', '<h1>Next</h1>', '<meta name="krate-build" content="build-b">') };
    routes['/same'] = { body: page('Same', `<h1>Same</h1>${link('/next', 'Next')}`, '<meta name="krate-build" content="build-a">') };
    document.querySelector('#root')!.insertAdjacentHTML('beforeend', link('/same', 'Same'));
    click(document.querySelector('a[href="/same"]')!);
    await settle();
    expect(document.querySelector('#root h1')!.textContent).toBe('Same');
    expect(hardNavs).toEqual([]);
    click(document.querySelector('a[href="/next"]')!);
    await settle();
    expect(hardNavs).toEqual([['http://localhost:3000/next', false]]);
    expect(document.querySelector('#root h1')!.textContent).toBe('Same');
  });

  it('swaps documents that carry no build (dev)', async () => {
    routes['/next'] = { body: page('Next', '<h1>Next</h1>', '<meta name="krate-build" content="build-b">') };
    document.querySelector('#root')!.insertAdjacentHTML('beforeend', link('/next', 'Next'));
    click(document.querySelector('a[href="/next"]')!);
    await settle();
    expect(hardNavs).toEqual([]);
    expect(document.querySelector('#root h1')!.textContent).toBe('Next');
  });

  it('swaps the app root, title, history and announces the route', async () => {
    const nav = events('krate:navigate');
    click(document.querySelector('a[href="/about"]')!);
    await settle();
    expect(location.pathname).toBe('/about');
    expect(document.querySelector('#root h1')!.textContent).toBe('About');
    expect(document.title).toBe('About');
    expect(nav).toHaveLength(1);
    expect(document.getElementById('__krate-route-announcer')!.textContent).toBe('About');
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('follows html and body attribute changes and keeps runtime-set ones', async () => {
    routes['/themed'] = {
      body: '<!doctype html><html class="dark" lang="fr"><head><title>T</title></head><body data-x="1"><div id="root"><h1>T</h1></div></body></html>',
    };
    document.documentElement.setAttribute('data-runtime', '1');
    await krateRouter.push('/themed');
    await settle();
    expect(document.documentElement.getAttribute('class')).toBe('dark');
    expect(document.documentElement.getAttribute('lang')).toBe('fr');
    expect(document.body.getAttribute('data-x')).toBe('1');
    expect(document.documentElement.getAttribute('data-runtime')).toBe('1');
    await krateRouter.push('/about');
    await settle();
    expect(document.documentElement.hasAttribute('class')).toBe(false);
    expect(document.body.hasAttribute('data-x')).toBe(false);
    expect(document.documentElement.getAttribute('data-runtime')).toBe('1');
  });

  it('hard-navigates when a redirect leaves the origin', async () => {
    routes['/out'] = { body: page('x', ''), redirect: 'https://example.com/elsewhere' };
    await krateRouter.push('/out');
    expect(hardNavs[0][0]).toBe('https://example.com/elsewhere');
  });
});

describe('focus', () => {
  const search = (q: string) =>
    page('Store', `<div><input aria-label="Search templates" value="${q}"><input aria-label="Other"></div>${q ? '<button aria-label="Clear">x</button>' : ''}`);

  // A query-only navigation (router.replace('?q=...')) or a refresh replaces
  // the page DOM; the focused control keeps focus, as in React.
  it('keeps focus on the same control across a same-page navigation', async () => {
    routes['/store?q=cv'] = { body: search('cv') };
    routes['/store'] = { body: search('') };
    await krateRouter.push('/store?q=cv');
    await settle();
    const input = document.querySelector('input[aria-label="Search templates"]') as HTMLInputElement;
    input.focus();
    input.setSelectionRange(0, 0);
    await krateRouter.replace('/store', { scroll: false });
    await settle();
    const now = document.querySelector('input[aria-label="Search templates"]') as HTMLInputElement;
    expect(now).not.toBe(input);
    expect(document.activeElement).toBe(now);

    (document.querySelector('input[aria-label="Other"]') as HTMLInputElement).focus();
    await krateRouter.refresh();
    await settle();
    expect(document.activeElement).toBe(document.querySelector('input[aria-label="Other"]'));
  });

  it('moves focus to the content on a navigation to another page', async () => {
    routes['/store'] = { body: search('') };
    await krateRouter.push('/store');
    await settle();
    (document.querySelector('input[aria-label="Search templates"]') as HTMLInputElement).focus();
    await krateRouter.push('/about');
    await settle();
    expect(document.activeElement).toBe(document.getElementById('root'));
  });
});

// Islands as the island loader lists them: a record with the handle its
// chunk's mount returned, on the island's open comment.
interface FakeIsland {
  name: string;
  status: string;
  start: Comment;
  handle: { update: ReturnType<typeof vi.fn>; unmount: ReturnType<typeof vi.fn>; slots: never[] };
  connectedAtUnmount?: boolean;
  gone?: boolean;
}

function islandHTML(e: string, props: unknown, html: string): string {
  return `<!--krate-island:${JSON.stringify({ m: 'cm', e, s: '/chunks/' + e + '.js', p: props })}-->${html}<!--/krate-island-->`;
}

/** Mounts every island of the document not mounted yet (what the loader does after a swap). */
function mountIslands(onUnmount?: (r: FakeIsland) => void): FakeIsland[] {
  const out: FakeIsland[] = [];
  const w = document.createTreeWalker(document.body, 128);
  for (let n = w.nextNode() as Comment | null; n; n = w.nextNode() as Comment | null) {
    if (!n.data.startsWith('krate-island:') || (n as any).__krateIsland) continue;
    const rec: FakeIsland = {
      name: JSON.parse(n.data.slice(13)).e,
      status: 'hydrated',
      start: n,
      handle: {
        update: vi.fn(),
        unmount: vi.fn(() => {
          rec.connectedAtUnmount = rec.start.isConnected;
          if (onUnmount) onUnmount(rec);
        }),
        slots: [],
      },
    };
    (n as any).__krateIsland = rec;
    out.push(rec);
  }
  return out;
}

describe('islands across a swap', () => {
  // The island loader chunk installs the island-preserving swap.
  beforeEach(() => {
    (globalThis as any).__krateIslandSwap = { swap: swapPreservingIslands, unmount: unmountIslandsIn };
  });
  afterEach(() => {
    delete (globalThis as any).__krateIslandSwap;
  });

  const order = (shares: number) =>
    page('Order', `<main><h1>Order 1</h1><p id="shares">${shares} shares</p><div class="actions">${islandHTML('ShareButton', { orderId: 1 }, '<button id="share">Share</button>')}</div></main>`);

  it('a revalidating server action refreshes the page in place, keeping its islands mounted', async () => {
    routes['/orders/1'] = { body: order(0) };
    routes['/__krate/action/share'] = {
      type: 'application/json',
      body: JSON.stringify({ ok: true, result: { url: 'x' }, revalidated: true, revalidation: { paths: [{ path: '/dashboard/shares', type: 'page' }] } }),
    };
    await krateRouter.push('/orders/1');
    await settle();
    const [share] = mountIslands();
    const button = document.getElementById('share');
    // The island opened a dialog in a portal.
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.appendChild(dialog);
    routes['/orders/1'] = { body: order(1) };
    fetchMock.mockClear();
    await callServerAction('/__krate/action/share', [1]);
    await settle();
    // Like Next, a revalidation of another path still refreshes the current
    // route (the server rendered it with fresh data)...
    expect(fetchMock.mock.calls.map((c) => new URL(c[0], location.href).pathname)).toEqual(['/__krate/action/share', '/orders/1']);
    expect(document.getElementById('shares')!.textContent).toBe('1 shares');
    // ...in place: the island keeps its DOM and its root, its dialog stays
    // driven by it.
    expect(document.getElementById('share')).toBe(button);
    expect(share.handle.unmount).not.toHaveBeenCalled();
    expect(share.handle.update).not.toHaveBeenCalled();
    expect(mountIslands()).toEqual([]);
    expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(1);
  });

  it('router.replace to the same page keeps a focused input of an island, re-rendering it with new props', async () => {
    const store = (q: string) =>
      page('Store', `<main><div class="filters">${islandHTML('StoreFilters', { q }, `<input aria-label="Search templates" value="${q}"><button>Clear</button>`)}</div><ul><li>${q || 'all'}</li></ul></main>`);
    routes['/templates?q=cv'] = { body: store('cv') };
    routes['/templates'] = { body: store('') };
    await krateRouter.push('/templates?q=cv');
    await settle();
    const [filters] = mountIslands();
    const input = document.querySelector('input[aria-label="Search templates"]') as HTMLInputElement;
    input.focus();
    const blurs = vi.fn();
    input.addEventListener('blur', blurs);
    await krateRouter.replace('/templates', { scroll: false });
    await settle();
    expect(document.querySelector('input[aria-label="Search templates"]')).toBe(input);
    expect(document.activeElement).toBe(input);
    expect(blurs).not.toHaveBeenCalled();
    expect(filters.handle.update).toHaveBeenCalledWith({ q: '' });
    expect(filters.handle.unmount).not.toHaveBeenCalled();
    expect(document.querySelector('li')!.textContent).toBe('all');
  });

  it('keeps an island around the whole page and the island in its server children', async () => {
    const wrapped = (q: string) =>
      page(
        'Store',
        islandHTML(
          'Providers',
          { __krateChildren: { __krateSlotRef: 'p' + q } },
          `<!--krate-slot:p${q}--><div class="shell">${islandHTML('Filters', { q }, `<input id="q" value="${q}">`)}<ul><li>${q || 'all'}</li></ul></div><!--/krate-slot:p${q}--><section id="toaster"></section>`,
        ),
      );
    routes['/wrapped?q=cv'] = { body: wrapped('cv') };
    routes['/wrapped'] = { body: wrapped('') };
    await krateRouter.push('/wrapped?q=cv');
    await settle();
    const [providers, filters] = mountIslands();
    // Providers adopted its server children (the slot markers go, the nodes stay).
    const open = Array.from(document.getElementById('root')!.childNodes).find((n) => n.nodeType === 8 && (n as Comment).data === 'krate-slot:pcv')!;
    const shell = document.querySelector('.shell')!;
    open.parentNode!.removeChild(open.nextSibling!.nextSibling!);
    open.parentNode!.removeChild(open);
    (providers.handle as any).slots = [{ id: 'pcv', html: shell.outerHTML, set: [shell] }];
    const input = document.getElementById('q') as HTMLInputElement;
    input.focus();
    await krateRouter.replace('/wrapped', { scroll: false });
    await settle();
    expect(document.querySelector('.shell')).toBe(shell);
    expect(document.getElementById('q')).toBe(input);
    expect(document.activeElement).toBe(input);
    expect(document.querySelector('li')!.textContent).toBe('all');
    expect(providers.handle.unmount).not.toHaveBeenCalled();
    expect(providers.handle.update).not.toHaveBeenCalled();
    expect(filters.handle.unmount).not.toHaveBeenCalled();
    expect(filters.handle.update).toHaveBeenCalledWith({ q: '' });
  });

  it('a navigation that drops an island unmounts it before its markup goes', async () => {
    routes['/orders/1'] = { body: order(0) };
    await krateRouter.push('/orders/1');
    await settle();
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.appendChild(dialog);
    const [share] = mountIslands(() => dialog.remove());
    await krateRouter.push('/about');
    await settle();
    expect(share.handle.unmount).toHaveBeenCalledTimes(1);
    expect(share.connectedAtUnmount).toBe(true);
    expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(0);
    expect(document.querySelector('#root h1')!.textContent).toBe('About');
  });

  it('a navigation to another page remounts an island whose props differ', async () => {
    const post = (id: number) => page('Post', `<main>${islandHTML('Like', { id }, `<button id="like">${id}</button>`)}</main>`);
    routes['/posts/1'] = { body: post(1) };
    routes['/posts/2'] = { body: post(2) };
    await krateRouter.push('/posts/1');
    await settle();
    const [like] = mountIslands();
    const button = document.getElementById('like');
    await krateRouter.push('/posts/2');
    await settle();
    expect(like.handle.unmount).toHaveBeenCalled();
    expect(document.getElementById('like')).not.toBe(button);
    expect(document.getElementById('like')!.textContent).toBe('2');
  });
});

describe('a second copy of the router module', () => {
  // Island bundles carry their own router.ts; its useRouter().replace() used to
  // do a full document load because that copy is never initialized.
  it('hands navigations to the initialized router', async () => {
    const spec = './router?island-copy';
    const copy = (await import(/* @vite-ignore */ spec)) as typeof import('./router');
    expect(copy.krateRouter).not.toBe(krateRouter);
    const seen: string[] = [];
    const off = copy.subscribeNavigation((s) => seen.push(s.pathname + s.search));
    routes['/store?q=cv'] = { body: page('Store', '<input aria-label="q">') };
    await copy.krateRouter.replace('/store?q=cv', { scroll: false });
    await settle();
    expect(hardNavs).toEqual([]);
    expect(location.pathname + location.search).toBe('/store?q=cv');
    expect(copy.getNavigationState().search).toBe('?q=cv');
    expect(seen).toContain('/store?q=cv');
    off();
  });

  // A page with islands only has no page script to start the router.
  it('starts the page router when it has not started yet', async () => {
    destroyRouter();
    const g = globalThis as any;
    g.initRouter = initRouter;
    g.krateRouter = krateRouter;
    try {
      const spec = './router?island-copy-start';
      const copy = (await import(/* @vite-ignore */ spec)) as typeof import('./router');
      routes['/templates'] = { body: page('Templates', '<input aria-label="q">') };
      await copy.krateRouter.replace('/templates', { scroll: false });
      await settle();
      expect(hardNavs).toEqual([]);
      expect(location.pathname).toBe('/templates');
      expect(g[Symbol.for('krate.router')]).toBe(krateRouter);
    } finally {
      delete g.initRouter;
      delete g.krateRouter;
    }
  });

  it('falls back to the page navigate when the page registered no router', async () => {
    destroyRouter();
    const g = globalThis as any;
    const nav = vi.fn(() => false);
    g.navigate = nav;
    g.krateRouter = { push() {} };
    try {
      const spec = './router?island-copy-navigate';
      const copy = (await import(/* @vite-ignore */ spec)) as typeof import('./router');
      await copy.krateRouter.replace('/templates', { scroll: false });
      await copy.krateRouter.push('/store');
      expect(nav.mock.calls).toEqual([
        ['/templates', { scroll: false, replace: true }],
        ['/store', { replace: false }],
      ]);
    } finally {
      delete g.navigate;
      delete g.krateRouter;
    }
  });
});

describe('races', () => {
  it('a slower superseded navigation never overwrites a newer one', async () => {
    let open!: () => void;
    routes['/slow'] = { body: page('Slow', '<h1>Slow</h1>'), gate: new Promise<void>((r) => (open = r)) };
    const first = krateRouter.push('/slow');
    const second = krateRouter.push('/about');
    await second;
    open();
    await first;
    await settle();
    expect(document.title).toBe('About');
    expect(location.pathname).toBe('/about');
  });
});

describe('pending navigation', () => {
  const wait = (ms: number) => new Promise((r) => setTimeout(r, ms));
  const withLoading = () => {
    document.getElementById('root')!.insertAdjacentHTML('beforeend', '<template data-krate-loading><p id="loading-ui">Loading</p></template>');
  };

  it('keeps the old page visible and marks <html> while the document loads', async () => {
    let open!: () => void;
    routes['/slow'] = { body: page('Slow', '<h1>Slow</h1>'), gate: new Promise<void>((r) => (open = r)) };
    const seen: string[] = [];
    krateRouter.subscribe((s) => seen.push(s.status));
    const nav = krateRouter.push('/slow');
    await wait(200);
    const root = document.getElementById('root')!;
    expect(root.style.opacity).toBe('');
    expect(root.style.transition).toBe('');
    expect(document.querySelector('#root h1')!.textContent).toBe('Home');
    expect(document.documentElement.hasAttribute('data-krate-navigating')).toBe(true);
    open();
    await nav;
    expect(document.querySelector('#root h1')!.textContent).toBe('Slow');
    expect(document.documentElement.hasAttribute('data-krate-navigating')).toBe(false);
    expect(root.style.opacity).toBe('');
    expect(seen).toEqual(['loading', 'idle']);
  });

  it('shows the loading UI only once the navigation has been pending a while', async () => {
    withLoading();
    let open!: () => void;
    routes['/slow'] = { body: page('Slow', '<h1>Slow</h1>'), gate: new Promise<void>((r) => (open = r)) };
    const nav = krateRouter.push('/slow');
    await wait(40);
    expect(document.getElementById('loading-ui')).toBeNull();
    await wait(120);
    expect(document.getElementById('loading-ui')).not.toBeNull();
    // The overlay does not replace the page.
    expect(document.querySelector('#root h1')!.textContent).toBe('Home');
    open();
    await nav;
    expect(document.getElementById('loading-ui')).toBeNull();
  });

  it('never flashes the loading UI for a fast response', async () => {
    withLoading();
    let open!: () => void;
    routes['/quick'] = { body: page('Quick', '<h1>Quick</h1>'), gate: new Promise<void>((r) => (open = r)) };
    const appended = vi.fn();
    const obs = new MutationObserver((recs) => recs.forEach((r) => r.addedNodes.forEach((n) => (n as Element).id === 'loading-ui' && appended())));
    obs.observe(document.body, { childList: true, subtree: true });
    const nav = krateRouter.push('/quick');
    await wait(30);
    open();
    await nav;
    await wait(150);
    obs.disconnect();
    expect(appended).not.toHaveBeenCalled();
    expect(document.querySelector('#root h1')!.textContent).toBe('Quick');
  });

  it('treats a prefetch in flight like a cached document', async () => {
    withLoading();
    let open!: () => void;
    routes['/about'] = { ...routes['/about'], gate: new Promise<void>((r) => (open = r)) };
    void krateRouter.prefetch('/about');
    const nav = krateRouter.push('/about');
    await wait(160);
    expect(document.getElementById('loading-ui')).toBeNull();
    open();
    await nav;
    expect(document.querySelector('#root h1')!.textContent).toBe('About');
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it('warms the stylesheets of a prefetched document', async () => {
    document.head.insertAdjacentHTML('beforeend', '<link rel="stylesheet" href="/base.css" media="not all">');
    routes['/styled'] = { body: page('Styled', '<h1>Styled</h1>', '<link rel="stylesheet" href="/base.css"><link rel="stylesheet" href="/styled.css">') };
    await krateRouter.prefetch('/styled');
    const hints = Array.from(document.querySelectorAll('link[rel="prefetch"]')).map((l) => [new URL((l as HTMLLinkElement).href).pathname, l.getAttribute('as')]);
    expect(hints).toEqual([['/styled.css', 'style']]);
  });
});

describe('a kept provider island whose server children change', () => {
  // A layout renders a "use client" provider around {children} with the same
  // props on every page of the section; each page puts other islands in it.
  beforeEach(() => {
    (globalThis as any).__krateIslandSwap = { swap: swapPreservingIslands, unmount: unmountIslandsIn };
  });
  afterEach(() => {
    delete (globalThis as any).__krateIslandSwap;
  });
  let seq = 0;
  const section = (title: string, body: string, v = 0) => {
    seq++;
    return page(
      title,
      wrapper(
        'ShellFrame',
        {},
        's' + seq,
        `<nav>${link('/ws/modules', 'Modules')}${link('/ws/brand', 'Brand')}${link('/ws/m', 'List')}</nav><main id="main">${wrapper('BotWorkspaceProvider', { value: 'bot@' + v }, 'b' + seq, body)}</main>`,
      ),
    );
  };
  const pages: Record<string, (v?: number) => string> = {
    '/ws/modules': (v) => section('Modules', `<div>bar</div><header>Modules</header>${srv('ModulesList', {}, '<ul>modules</ul>')}`, v),
    '/ws/brand': (v) => section('Brand', `<div>bar</div><header>Brand kit</header>${srv('BrandForm', {}, '<form>brand</form>')}`, v),
    '/ws/m': (v) => section('List', `<header>Module list</header>${srv('ModuleRows', {}, '<ol>rows</ol>')}${link('/ws/m/base', 'base', 'id="to-detail"')}`, v),
    '/ws/m/base': (v) => section('Detail', `<nav>${link('/ws/m', 'all', 'id="to-list"')}</nav><section><header>Module detail</header>${srv('ModuleDetail', {}, '<article>base</article>')}</section>`, v),
  };
  let recs: SlotFake[] = [];
  const live = (name: string) => recs.filter((r) => r.name === name && !r.gone);
  // After a swap the loader mounts the new islands; the invariants hold and
  // the provider's range holds exactly the page.
  const after = (text: string) => {
    recs.push(...mountFakes(document.body));
    expect(checkIslands(recs)).toEqual([]);
    const [p] = live('BotWorkspaceProvider');
    let inside = '';
    for (let n = p.start!.nextSibling; n && n !== p.end; n = n.nextSibling) inside += n.nodeType === 8 ? '' : n.textContent;
    let rest = '';
    for (let n = p.end!.nextSibling; n; n = n.nextSibling) rest += n.textContent;
    expect(inside).toBe(text);
    expect(rest).toBe('');
  };
  const pop = traverse;
  const start = async (path: string) => {
    for (const p in pages) routes[p] = { body: pages[p]() };
    await krateRouter.push(path);
    await settle();
    recs = mountFakes(document.body);
  };

  it('a link, back and forward render each page in the kept provider and unmount the islands of the page left', async () => {
    await start('/ws/modules');
    const [shell] = live('ShellFrame');
    const [bwp] = live('BotWorkspaceProvider');
    const [list] = live('ModulesList');
    click(document.querySelector('a[href="/ws/brand"]')!);
    await settle();
    after('barBrand kitbrand');
    expect(list.handle.unmount).toHaveBeenCalledTimes(1);
    expect(list.connectedAtUnmount).toBe(true);
    expect(shell.handle.sync).toHaveBeenCalled();
    const [form] = live('BrandForm');
    await pop('back');
    after('barModulesmodules');
    expect(form.handle.unmount).toHaveBeenCalledTimes(1);
    await pop('forward');
    after('barBrand kitbrand');
    expect(live('ModulesList')).toHaveLength(0);
    expect(bwp.handle.unmount).not.toHaveBeenCalled();
    expect(shell.handle.unmount).not.toHaveBeenCalled();
  });

  it('list -> detail -> list with in-page links, and back', async () => {
    await start('/ws/m');
    const [bwp] = live('BotWorkspaceProvider');
    const [rows] = live('ModuleRows');
    click(document.getElementById('to-detail')!);
    await settle();
    after('allModule detailbase');
    expect(rows.handle.unmount).toHaveBeenCalled();
    const [detail] = live('ModuleDetail');
    click(document.getElementById('to-list')!);
    await settle();
    after('Module listrowsbase');
    expect(detail.handle.unmount).toHaveBeenCalled();
    await pop('back');
    after('allModule detailbase');
    expect(bwp.handle.unmount).not.toHaveBeenCalled();
    expect(live('ShellFrame')[0].handle.sync).toHaveBeenCalledTimes(3);
  });

  it('a refresh that changes the provider\'s props and the shape of its children', async () => {
    await start('/ws/brand');
    const [bwp] = live('BotWorkspaceProvider');
    const [form] = live('BrandForm');
    routes['/ws/brand'] = { body: section('Brand', `<div>bar</div><header>Brand kit</header>${srv('BrandForm', {}, '<form>brand</form>')}${srv('SaveBar', {}, '<button>save</button>')}`, 1) };
    await krateRouter.refresh();
    await settle();
    after('barBrand kitbrandsave');
    expect(bwp.handle.update.mock.calls[0][0]).toEqual({ value: 'bot@1', __krateChildren: { __krateSlotRef: 'b' + seq } });
    expect(form.handle.unmount).toHaveBeenCalled();
    expect(bwp.handle.unmount).not.toHaveBeenCalled();
    expect(live('ShellFrame')[0].handle.sync).toHaveBeenCalled();
  });
});

describe('back/forward cache', () => {
  const docFetches = () => fetchMock.mock.calls.map((c) => new URL(c[0], location.href).pathname);
  const back = () => traverse('back');
  const forward = () => traverse('forward');

  it('renders a visited entry without fetching it again', async () => {
    await krateRouter.push('/about');
    await krateRouter.push('/docs');
    // Let the idle fetch of the first entry run.
    await vi.waitFor(() => expect(docFetches()).toContain('/'), { timeout: 30_000 });
    await settle();
    fetchMock.mockClear();
    await back();
    expect(location.pathname).toBe('/about');
    expect(document.querySelector('#root h1')!.textContent).toBe('About');
    await forward();
    expect(document.querySelector('#root h1')!.textContent).toBe('Docs');
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('restores the saved scroll position of a cached entry', async () => {
    await krateRouter.push('/about');
    window.scrollTo(0, 420);
    await krateRouter.push('/docs');
    const scrolls: number[] = [];
    const spy = vi.spyOn(window, 'scrollTo').mockImplementation(((x: number, y: number) => scrolls.push(y)) as any);
    await back();
    expect(scrolls).toContain(420);
    spy.mockRestore();
  });

  it('focuses the target of a hash link, as the browser does', async () => {
    routes['/about'] = { body: page('About', `<h1>About</h1><input id="email">`) };
    await krateRouter.push('/about');
    await krateRouter.push('/about#email');
    expect(document.activeElement!.id).toBe('email');
  });

  it('focuses a hash target that takes no focus until the focus leaves it', async () => {
    routes['/about'] = { body: page('About', `<h2 id="more">More</h2><form id="form"><input name="focus"></form><input id="email">`) };
    await krateRouter.push('/about');
    await krateRouter.push('/about#more');
    const heading = document.getElementById('more')!;
    expect(document.activeElement).toBe(heading);
    document.getElementById('email')!.focus();
    expect(heading.hasAttribute('tabindex')).toBe(false);
    await krateRouter.push('/about#form');
    expect(document.activeElement!.id).toBe('form');
  });

  it('leaves the focus alone when a page with a hash refreshes', async () => {
    routes['/about'] = { body: page('About', `<h2 id="more">More</h2><input id="email">`) };
    await krateRouter.push('/about#more');
    document.getElementById('email')!.focus();
    await krateRouter.refresh();
    expect(document.activeElement!.id).toBe('email');
  });

  it('scrolls through a registered page scroller and natively without one', async () => {
    const calls: string[] = [];
    (globalThis as any).__krate_scroller = {
      scrollTo: (target: number | Element, reason: string) =>
        calls.push(`${reason}:${typeof target === 'number' ? target : (target as Element).id}`),
      resize: () => calls.push('resize'),
    };
    const native = vi.spyOn(window, 'scrollTo').mockImplementation((() => {}) as any);
    try {
      routes['/about'] = { body: page('About', `<h1>About</h1><h2 id="team">Team</h2>`) };
      await krateRouter.push('/about');
      expect(calls).toEqual(['resize', 'top:0']);
      calls.length = 0;
      await krateRouter.push('/about#team');
      expect(calls).toEqual(['hash:team']);
      calls.length = 0;
      await krateRouter.push('/docs');
      await back();
      expect(calls[0]).toBe('resize');
      expect(calls.some((c) => c.startsWith('restore:'))).toBe(true);
      expect(native).not.toHaveBeenCalled();
      delete (globalThis as any).__krate_scroller;
      await krateRouter.push('/docs');
      expect(native).toHaveBeenCalledWith(0, 0);
    } finally {
      delete (globalThis as any).__krate_scroller;
      native.mockRestore();
    }
  });

  it('fetches the first, hard-loaded entry in idle time and serves back from it', async () => {
    routes['/'] = { body: page('Home', `<h1>Home again</h1>${link('/about', 'About')}`) };
    await krateRouter.push('/about');
    await vi.waitFor(() => expect(docFetches()).toEqual(['/about', '/']), { timeout: 30_000 });
    await settle();
    fetchMock.mockClear();
    await back();
    expect(location.pathname).toBe('/');
    expect(document.querySelector('#root h1')!.textContent).toBe('Home again');
    expect(fetchMock).not.toHaveBeenCalled();
  });

  it('skips the idle fetch of the first entry once the page is unloading', async () => {
    const added = vi.spyOn(window, 'addEventListener');
    const removed = vi.spyOn(window, 'removeEventListener');
    try {
      await krateRouter.push('/about');
      // A hard navigation (or the end of a redirecting action) is pending: a
      // fetch started now fails, and WebKit reports it as a page error.
      window.dispatchEvent(new Event('beforeunload'));
      await new Promise((r) => setTimeout(r, 120));
      expect(docFetches()).toEqual(['/about']);
      // The listener is only attached while the copy is pending.
      const onUnload = added.mock.calls.find((c) => c[0] === 'beforeunload')?.[1];
      expect(onUnload).toBeTypeOf('function');
      expect(removed.mock.calls.some((c) => c[0] === 'beforeunload' && c[1] === onUnload)).toBe(true);
    } finally {
      added.mockRestore();
      removed.mockRestore();
    }
  });

  it('does not keep a first entry the server marked no-store', async () => {
    routes['/'] = { body: page('Home', '<h1>Home again</h1>'), headers: { 'cache-control': 'private, no-store' } };
    await krateRouter.push('/about');
    await vi.waitFor(() => expect(docFetches()).toContain('/'), { timeout: 30_000 });
    await settle();
    fetchMock.mockClear();
    await back();
    expect(docFetches()).toEqual(['/']);
  });

  it('drops the stored documents when the data is invalidated', async () => {
    await krateRouter.push('/about');
    await krateRouter.push('/docs');
    routes['/about'] = { body: page('About', '<h1>About v2</h1>') };
    krateRouter.invalidate();
    fetchMock.mockClear();
    await back();
    expect(docFetches()).toEqual(['/about']);
    expect(document.querySelector('#root h1')!.textContent).toBe('About v2');
  });

  it('router.refresh() always fetches the current route', async () => {
    await krateRouter.push('/about');
    routes['/about'] = { body: page('About', '<h1>About v2</h1>') };
    fetchMock.mockClear();
    await krateRouter.refresh();
    expect(docFetches()).toEqual(['/about']);
    expect(document.querySelector('#root h1')!.textContent).toBe('About v2');
    // The refreshed document is the one back/forward restores.
    await krateRouter.push('/docs');
    fetchMock.mockClear();
    await back();
    // The idle copy of the first entry may still come.
    expect(docFetches()).not.toContain('/about');
    expect(document.querySelector('#root h1')!.textContent).toBe('About v2');
  });
});

describe('view transitions', () => {
  it('cross-fades a change of page but not a refresh or a query change', async () => {
    (globalThis as any).__KRATE_CFG__ = { viewTransitions: true };
    const start = vi.fn((cb: () => void) => {
      cb();
      return { finished: Promise.resolve(), ready: Promise.resolve(), updateCallbackDone: Promise.resolve() };
    });
    (document as any).startViewTransition = start;
    routes['/about?q=1'] = { body: page('About', '<h1>About q</h1>') };
    await krateRouter.push('/about');
    expect(start).toHaveBeenCalledTimes(1);
    await krateRouter.replace('/about?q=1');
    expect(document.querySelector('#root h1')!.textContent).toBe('About q');
    await krateRouter.refresh();
    expect(start).toHaveBeenCalledTimes(1);
    await krateRouter.push('/docs');
    expect(start).toHaveBeenCalledTimes(2);
    // Back to another page is a change of page too (the location already
    // shows the target when popstate fires).
    await traverse('back');
    expect(document.querySelector('#root h1')!.textContent).toBe('About q');
    expect(start).toHaveBeenCalledTimes(3);
  });
});
