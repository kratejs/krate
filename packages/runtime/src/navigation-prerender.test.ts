// @vitest-environment node
import { afterEach, describe, expect, it } from 'vitest';
import { krateCurrentRoute } from './navigation.js';
import { createValueNavigationHooks } from './navigation-react.js';

type PrerenderGlobals = { __KRATE_PRERENDER__?: unknown; __KRATE_PRERENDER_NAV_UNKNOWN__?: boolean };
const g = globalThis as PrerenderGlobals;

const hooks = () => createValueNavigationHooks((_subscribe, getSnapshot) => getSnapshot());

describe('router hooks in a build-time island render', () => {
  afterEach(() => {
    delete g.__KRATE_PRERENDER__;
    delete g.__KRATE_PRERENDER_NAV_UNKNOWN__;
  });

  it('read the page the compiler renders instead of "/"', () => {
    g.__KRATE_PRERENDER__ = { pathname: '/docs/intro/', route: '/docs/[slug]' };
    const h = hooks();
    expect(h.usePathname()).toBe('/docs/intro');
    expect(h.useParams()).toEqual({ slug: 'intro' });
    expect(h.useSelectedLayoutSegment()).toBe('docs');
    expect(g.__KRATE_PRERENDER_NAV_UNKNOWN__).toBeUndefined();
  });

  it('read each page in turn through krateCurrentRoute()', () => {
    for (const pathname of ['/a', '/b/', '/a']) {
      g.__KRATE_PRERENDER__ = { pathname };
      expect(krateCurrentRoute()).toEqual({ pathname: pathname.replace(/\/$/, ''), search: '', params: {} });
    }
  });

  it('flag a path or query the build cannot know', () => {
    expect(hooks().usePathname()).toBe('/');
    expect(g.__KRATE_PRERENDER_NAV_UNKNOWN__).toBe(true);
    delete g.__KRATE_PRERENDER_NAV_UNKNOWN__;
    g.__KRATE_PRERENDER__ = { pathname: '/shop' };
    expect(hooks().useSearchParams().toString()).toBe('');
    expect(g.__KRATE_PRERENDER_NAV_UNKNOWN__).toBe(true);
  });
});
