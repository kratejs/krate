import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Link, renderToString } from './server';
import { h } from './dom';
import { Link as ClientLink } from './builtin-tags';
import { createSignal } from './signal';

beforeEach(() => {
  (globalThis as any).__KRATE_CFG__ = { basePath: '/app' };
});

afterEach(() => {
  delete (globalThis as any).__KRATE_CFG__;
});

describe('<Link basePath={false}>', () => {
  it('server render: adds the base path by default and not when opted out', () => {
    const inSite = renderToString(Link({ href: '/pricing', children: 'a' }));
    expect(inSite).toContain('href="/app/pricing"');
    expect(inSite).toContain('data-krate-link');

    const outside = renderToString(Link({ href: '/pricing', basePath: false, children: 'a' }));
    expect(outside).toContain('href="/pricing"');
    expect(outside).toContain('data-krate-external');
    expect(outside).toContain('data-krate-no-base');
    expect(outside).not.toContain('data-krate-link');
    expect(outside).not.toContain('basePath');
  });

  it('client render: data-krate-no-base keeps the href as written', () => {
    const link = h('a', { href: '/pricing', 'data-krate-link': true }, 'a') as unknown as Element;
    expect(link.getAttribute('href')).toBe('/app/pricing');

    const outside = h('a', { href: '/pricing', 'data-krate-external': true, 'data-krate-no-base': true }, 'a') as unknown as Element;
    expect(outside.getAttribute('href')).toBe('/pricing');
  });

  it('server render: marks exact and segment active links from request context', () => {
    const key = Symbol.for('krate.request.store');
    (globalThis as Record<symbol, unknown>)[key] = {
      getStore: () => ({
        url: '/docs/intro',
        method: 'GET',
        headers: new Headers(),
        cookies: new Map(),
        params: {},
        searchParams: {},
      }),
    };
    try {
      const exact = renderToString(Link({ href: '/docs/intro', children: 'Intro' }));
      expect(exact).toContain('aria-current="page"');
      expect(exact).toContain('data-krate-active="exact"');

      const segment = renderToString(Link({ href: '/docs', children: 'Docs' }));
      expect(segment).not.toContain('aria-current');
      expect(segment).toContain('data-krate-active="segment"');

      const home = renderToString(Link({ href: '/', children: 'Home' }));
      expect(home).not.toContain('aria-current');
      expect(home).not.toContain('data-krate-active');
    } finally {
      delete (globalThis as Record<symbol, unknown>)[key];
    }
  });
});

describe('<Link> in the browser', () => {
  const attrs = (el: Element) =>
    Object.fromEntries(Array.from(el.attributes, (a) => [a.name, a.value] as const).sort(([a], [b]) => (a < b ? -1 : 1)));
  const inBrowser = (props: object) => attrs((ClientLink as any)({ ...props, children: 'x' }));
  const onServer = (props: object) => {
    const box = document.createElement('div');
    box.innerHTML = renderToString(Link({ ...props, children: 'x' }));
    return attrs(box.firstElementChild!);
  };

  it.each([
    { href: '/a' },
    { href: '/app/a' },
    { href: '/app' },
    { href: '/apple' },
    { href: '/a', prefetch: false, replace: true, scroll: false },
    { href: '/app/a', basePath: false },
    { href: '#part' },
    { href: '//cdn.example.com/x' },
    { href: 'https://example.com' },
    { href: 'mailto:a@example.com' },
    { href: '/a.pdf', download: 'a.pdf' },
    { href: 'relative' },
    { href: '/a', className: 'c', id: 'i', title: 't' },
  ])('writes what the server writes: %o', (props) => {
    expect(inBrowser(props)).toEqual(onServer(props));
  });

  it('shows the client router each link of the site, with its URL', async () => {
    const key = Symbol.for('krate.router');
    const seen: (string | null)[] = [];
    (globalThis as any)[key] = { mark: (el: Element) => seen.push(el.getAttribute('href')) };
    try {
      const [to, setTo] = createSignal('/a');
      (ClientLink as any)({ href: () => to(), children: 'x' });
      setTo('/b');
      await Promise.resolve();
      inBrowser({ href: 'https://example.com' });
      h('a', { href: '/plain' }, 'x');
      expect(seen).toEqual(['/app/a', '/app/b']);
    } finally {
      delete (globalThis as any)[key];
    }
  });

  it('adds the base path once', () => {
    expect(inBrowser({ href: '/a' }).href).toBe('/app/a');
    expect(inBrowser({ href: '/app/a' }).href).toBe('/app/a');
    expect(inBrowser({ href: '/apple' }).href).toBe('/app/apple');
  });

  it('follows props that change', async () => {
    const [id, setId] = createSignal(1);
    const link = (ClientLink as any)({
      get href() {
        return `/item/${id()}`;
      },
      get className() {
        return `n${id()}`;
      },
    }) as Element;
    expect([link.getAttribute('href'), link.className]).toEqual(['/app/item/1', 'n1']);
    setId(2);
    await Promise.resolve();
    expect([link.getAttribute('href'), link.className]).toEqual(['/app/item/2', 'n2']);
  });
});
