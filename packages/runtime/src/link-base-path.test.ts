import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Link, renderToString } from './server';
import { h } from './dom';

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
